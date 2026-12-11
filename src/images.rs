//! Descrição com imagens e armazenamento das imagens (sem dependência de GTK).
//!
//! A descrição de uma atividade é texto puro; cada imagem ocupa uma linha
//! própria com o token `![imagem](<nome>)`, onde `<nome>` é só o nome do
//! arquivo dentro de [`images_dir`] (ex.: `3f2a…c1-1a2b.png`). Uma linha que não
//! seja exatamente um token válido é texto comum.
//!
//! As imagens ficam em `images/`, ao lado do `tasks.json`, com nome derivado do
//! conteúdo (hash FNV-1a 64 + tamanho), então importar a mesma imagem duas
//! vezes reaproveita o arquivo. Arquivos que nenhuma atividade usa são
//! apagados por [`collect_garbage`] (chamado só na inicialização, porque o
//! "Desfazer" pode trazer atividades de volta durante a sessão).
#![allow(dead_code)] // a UI dos detalhes da atividade ainda não usa este módulo

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::model::TaskList;

/// Nome do diretório das imagens, ao lado do arquivo de dados.
pub const IMAGES_DIR_NAME: &str = "images";
/// Extensões aceitas (minúsculas; `jpeg` é guardado como `jpg`).
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg"];
/// Tamanho máximo de uma imagem importada (25 MB).
pub const MAX_IMAGE_BYTES: u64 = 25 * 1024 * 1024;

const TOKEN_PREFIX: &str = "![imagem](";
const TOKEN_SUFFIX: &str = ")";

/// Pedaço de uma descrição: texto (pode ter várias linhas) ou uma imagem.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Segment {
    Text(String),
    /// Nome do arquivo dentro de [`images_dir`].
    Image(String),
}

// ----- formato da descrição ---------------------------------------------------

/// `true` se `name` é um nome de imagem aceitável num token: só
/// `[A-Za-z0-9._-]`, sem começar com `.`, sem `..`, com uma extensão de
/// [`IMAGE_EXTENSIONS`] em minúsculas. Nunca contém separadores de caminho.
pub fn is_valid_image_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && !name.contains("..")
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-' | b'_'))
        && IMAGE_EXTENSIONS.contains(&ext)
}

/// Linha de token para a imagem `name` (sem `\n`).
pub fn image_token(name: &str) -> String {
    format!("{TOKEN_PREFIX}{name}{TOKEN_SUFFIX}")
}

/// Nome da imagem se a linha é exatamente um token válido.
fn parse_image_line(line: &str) -> Option<&str> {
    let name = line.strip_prefix(TOKEN_PREFIX)?.strip_suffix(TOKEN_SUFFIX)?;
    is_valid_image_name(name).then_some(name)
}

/// Divide a descrição em segmentos. Linhas de texto consecutivas formam um
/// único `Text` (unidas por `\n`); cada linha de token vira um `Image`.
/// Descrição vazia: nenhum segmento. `compose_description(&parse_description(s)) == s`
/// para qualquer `s`.
pub fn parse_description(description: &str) -> Vec<Segment> {
    let mut segments = Vec::new();
    if description.is_empty() {
        return segments;
    }
    let mut text: Option<String> = None;
    for line in description.split('\n') {
        if let Some(name) = parse_image_line(line) {
            if let Some(t) = text.take() {
                segments.push(Segment::Text(t));
            }
            segments.push(Segment::Image(name.to_owned()));
        } else if let Some(t) = &mut text {
            t.push('\n');
            t.push_str(line);
        } else {
            text = Some(line.to_owned());
        }
    }
    segments.extend(text.map(Segment::Text));
    segments
}

/// Junta os segmentos, um por linha (separados por `\n`). Inverso de
/// [`parse_description`] para segmentos "canônicos" (sem dois `Text` seguidos,
/// nomes válidos, texto sem linhas que pareçam tokens).
pub fn compose_description(segments: &[Segment]) -> String {
    let mut out = String::new();
    for (i, segment) in segments.iter().enumerate() {
        if i > 0 {
            out.push('\n');
        }
        match segment {
            Segment::Text(text) => out.push_str(text),
            Segment::Image(name) => out.push_str(&image_token(name)),
        }
    }
    out
}

/// Nomes de todas as imagens usadas por alguma atividade (pendente ou concluída).
pub fn referenced_images(list: &TaskList) -> HashSet<String> {
    list.pending()
        .iter()
        .chain(list.done())
        .flat_map(|task| parse_description(&task.description))
        .filter_map(|segment| match segment {
            Segment::Image(name) => Some(name),
            Segment::Text(_) => None,
        })
        .collect()
}

// ----- armazenamento -------------------------------------------------------------

/// Diretório `images/` ao lado do arquivo de dados (`tasks.json`).
pub fn images_dir(data_file: &Path) -> PathBuf {
    match data_file.parent() {
        Some(parent) => parent.join(IMAGES_DIR_NAME),
        None => PathBuf::from(IMAGES_DIR_NAME),
    }
}

/// Caminho da imagem `name` em `dir`, ou `None` se o nome não é válido
/// (protege contra tokens editados à mão). Não verifica se o arquivo existe.
pub fn image_path(dir: &Path, name: &str) -> Option<PathBuf> {
    is_valid_image_name(name).then(|| dir.join(name))
}

/// Guarda `bytes` em `dir` com nome derivado do conteúdo
/// (`<fnv1a64 hex>-<tamanho hex>.<ext>`) e devolve o nome. Se a mesma imagem já
/// existe, só devolve o nome. `ext` sem ponto, em qualquer caixa, de
/// [`IMAGE_EXTENSIONS`] (senão `InvalidInput`). Vazio: `InvalidInput`; acima de
/// [`MAX_IMAGE_BYTES`]: `FileTooLarge`. Gravação atômica; cria `dir`.
pub fn import_image_bytes(dir: &Path, bytes: &[u8], ext: &str) -> io::Result<String> {
    let ext = normalize_ext(ext).ok_or_else(unsupported_format)?;
    if bytes.is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "imagem vazia"));
    }
    if bytes.len() as u64 > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    fs::create_dir_all(dir)?;
    let base = format!("{:016x}-{:x}", fnv1a64(bytes), bytes.len());
    // Colisão de hash (mesmo nome, conteúdo diferente): tenta `-1`, `-2`, ...
    for n in 0..1000u32 {
        let name = if n == 0 {
            format!("{base}.{ext}")
        } else {
            format!("{base}-{n}.{ext}")
        };
        let path = dir.join(&name);
        match fs::read(&path) {
            Ok(existing) if existing == bytes => return Ok(name),
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                write_new_atomic(dir, &name, bytes)?;
                return Ok(name);
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("muitas colisões de nome de imagem"))
}

/// Importa o arquivo `src` (png, jpg/jpeg, gif, webp, bmp ou svg, pela extensão,
/// sem diferenciar maiúsculas) para `dir`; veja [`import_image_bytes`].
/// Extensão não aceita ou `src` que não é arquivo comum: `InvalidInput`.
pub fn import_image_file(dir: &Path, src: &Path) -> io::Result<String> {
    let ext = src
        .extension()
        .and_then(|e| e.to_str())
        .and_then(normalize_ext)
        .ok_or_else(unsupported_format)?;
    let file = File::open(src)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "não é um arquivo comum",
        ));
    }
    if meta.len() > MAX_IMAGE_BYTES {
        return Err(too_large());
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_IMAGE_BYTES + 1).read_to_end(&mut bytes)?;
    import_image_bytes(dir, &bytes, ext)
}

/// Apaga de `dir` as imagens que nenhuma atividade de `list` usa. Só considera
/// arquivos comuns com nome de imagem válido diretamente em `dir` (ignora
/// subdiretórios, links simbólicos, temporários de gravações em andamento e
/// qualquer outro arquivo). `dir` ausente: `Ok(0)`. Devolve quantos apagou.
pub fn collect_garbage(dir: &Path, list: &TaskList) -> io::Result<usize> {
    let referenced = referenced_images(list);
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let mut removed = 0;
    for entry in entries {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if !is_valid_image_name(name) || referenced.contains(name) {
            continue;
        }
        match fs::remove_file(dir.join(name)) {
            Ok(()) => removed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(removed)
}

/// Extensão normalizada (`jpeg` -> `jpg`), ou `None` se não é aceita.
fn normalize_ext(ext: &str) -> Option<&'static str> {
    let ext = ext.trim_start_matches('.').to_ascii_lowercase();
    match ext.as_str() {
        "jpeg" => Some("jpg"),
        _ => IMAGE_EXTENSIONS.iter().copied().find(|e| *e == ext),
    }
}

fn unsupported_format() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "formato de imagem não suportado (use png, jpg, gif, webp, bmp ou svg)",
    )
}

fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "imagem grande demais (máximo 25 MB)",
    )
}

/// FNV-1a de 64 bits: estável entre versões do Rust (ao contrário do `DefaultHasher`).
fn fnv1a64(bytes: &[u8]) -> u64 {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    bytes
        .iter()
        .fold(OFFSET, |hash, &b| (hash ^ u64::from(b)).wrapping_mul(PRIME))
}

/// Grava `dir/name` atomicamente via um temporário `.<name>.tmp-<pid>-<n>`
/// (nome inválido como imagem, então [`collect_garbage`] o ignora).
fn write_new_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU32 = AtomicU32::new(0);
    let tmp = dir.join(format!(
        ".{name}.tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, dir.join(name))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return result;
    }
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// Diretório temporário exclusivo, apagado no `drop`.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "notes-ubuntu-img-test-{}-{}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed),
                nanos,
                name
            ));
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn entries(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    fn text(s: &str) -> Segment {
        Segment::Text(s.to_owned())
    }

    fn image(s: &str) -> Segment {
        Segment::Image(s.to_owned())
    }

    fn assert_roundtrip(s: &str, expected: &[Segment]) {
        let segments = parse_description(s);
        assert_eq!(segments, expected, "parse de {s:?}");
        assert_eq!(compose_description(&segments), s, "compose de {s:?}");
    }

    #[test]
    fn valid_image_names() {
        for ok in ["a.png", "3f2a-1a.jpg", "x_y.svg", "A.b.webp", "f.gif", "f.bmp", "f.jpeg"] {
            assert!(is_valid_image_name(ok), "{ok:?}");
        }
        for bad in [
            "", ".png", "png", "a.PNG", "a.txt", "a", "../a.png", "a/b.png", "a\\b.png",
            "a..png", "/a.png", "a b.png", "a.png)", "ç.png", ".hidden.png",
        ] {
            assert!(!is_valid_image_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn parse_compose_roundtrip() {
        assert_roundtrip("", &[]);
        assert_roundtrip("só texto", &[text("só texto")]);
        assert_roundtrip("linha 1\nlinha 2\n", &[text("linha 1\nlinha 2\n")]);
        assert_roundtrip("\n", &[text("\n")]);
        assert_roundtrip(
            "antes\n![imagem](a.png)\ndepois",
            &[text("antes"), image("a.png"), text("depois")],
        );
        // Imagens seguidas, no início e no fim.
        assert_roundtrip(
            "![imagem](a.png)\n![imagem](b.jpg)",
            &[image("a.png"), image("b.jpg")],
        );
        assert_roundtrip(
            "![imagem](a.png)\n\n![imagem](b.jpg)\n",
            &[image("a.png"), text(""), image("b.jpg"), text("")],
        );
        assert_roundtrip("texto\n![imagem](a.png)", &[text("texto"), image("a.png")]);
        assert_roundtrip(
            "\n![imagem](a.png)\nfim sem quebra",
            &[text(""), image("a.png"), text("fim sem quebra")],
        );
    }

    #[test]
    fn lookalike_lines_stay_text() {
        for line in [
            " ![imagem](a.png)",
            "![imagem](a.png) ",
            "![imagem](a.png)\r",
            "![Imagem](a.png)",
            "![img](a.png)",
            "![imagem](a.png",
            "![imagem]()",
            "![imagem](../a.png)",
            "![imagem](dir/a.png)",
            "![imagem](/etc/a.png)",
            "![imagem](a..png)",
            "![imagem](a.exe)",
            "veja ![imagem](a.png) aqui",
        ] {
            let s = format!("x\n{line}\ny");
            assert_roundtrip(&s, &[text(&s)]);
        }
    }

    #[test]
    fn compose_canonical_segments_roundtrip() {
        let segments = vec![text("a\nb"), image("x.png"), image("y.gif"), text("c")];
        let s = compose_description(&segments);
        assert_eq!(s, "a\nb\n![imagem](x.png)\n![imagem](y.gif)\nc");
        assert_eq!(parse_description(&s), segments);
        assert_eq!(image_token("x.png"), "![imagem](x.png)");
    }

    #[test]
    fn referenced_images_covers_pending_and_done() {
        let mut list = TaskList::default();
        let a = list.add("a").unwrap();
        let b = list.add("b").unwrap();
        list.add("c").unwrap();
        list.set_description(a, "x\n![imagem](a.png)\n![imagem](b.png)");
        list.set_description(b, "![imagem](c.png)\n![imagem](../d.png)");
        list.set_done(b, true);
        let refs = referenced_images(&list);
        let mut refs: Vec<_> = refs.into_iter().collect();
        refs.sort();
        assert_eq!(refs, ["a.png", "b.png", "c.png"]);
    }

    #[test]
    fn images_dir_is_sibling_of_data_file() {
        assert_eq!(
            images_dir(Path::new("/x/notes-ubuntu/tasks.json")),
            Path::new("/x/notes-ubuntu/images")
        );
        assert_eq!(images_dir(Path::new("tasks.json")), Path::new("images"));
        assert_eq!(image_path(Path::new("/d"), "a.png"), Some(PathBuf::from("/d/a.png")));
        assert_eq!(image_path(Path::new("/d"), "../a.png"), None);
    }

    #[test]
    fn fnv_is_stable() {
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn import_bytes_dedups_and_normalizes_ext() {
        let tmp = TempDir::new("bytes");
        let dir = tmp.0.join("images");
        let a = import_image_bytes(&dir, b"conteudo A", "png").unwrap();
        assert!(is_valid_image_name(&a), "{a}");
        assert!(a.ends_with(".png"));
        assert_eq!(fs::read(dir.join(&a)).unwrap(), b"conteudo A");
        // Mesmo conteúdo: mesmo nome, nenhum arquivo novo.
        assert_eq!(import_image_bytes(&dir, b"conteudo A", ".PNG").unwrap(), a);
        let b = import_image_bytes(&dir, b"conteudo B", "png").unwrap();
        assert_ne!(a, b);
        let j = import_image_bytes(&dir, b"conteudo A", "JPEG").unwrap();
        assert!(j.ends_with(".jpg"), "{j}");
        assert_eq!(entries(&dir).len(), 3);

        for bad in ["txt", "", "exe", "png/../x"] {
            let e = import_image_bytes(&dir, b"x", bad).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{bad:?}");
        }
        let e = import_image_bytes(&dir, b"", "png").unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(entries(&dir).len(), 3, "sem temporários sobrando");
    }

    #[test]
    fn import_bytes_handles_name_collision() {
        let tmp = TempDir::new("collision");
        let dir = &tmp.0;
        let bytes = b"imagem real";
        let base = format!("{:016x}-{:x}", fnv1a64(bytes), bytes.len());
        // Outro conteúdo já ocupa o nome esperado.
        fs::write(dir.join(format!("{base}.png")), b"outra coisa").unwrap();
        let name = import_image_bytes(dir, bytes, "png").unwrap();
        assert_eq!(name, format!("{base}-1.png"));
        assert_eq!(fs::read(dir.join(&name)).unwrap(), bytes);
        assert_eq!(import_image_bytes(dir, bytes, "png").unwrap(), name);
        assert_eq!(fs::read(dir.join(format!("{base}.png"))).unwrap(), b"outra coisa");
    }

    #[test]
    fn import_file_checks_extension_and_size() {
        let tmp = TempDir::new("file");
        let src = tmp.0.join("src");
        let dir = tmp.0.join("images");
        fs::create_dir_all(&src).unwrap();
        for (file, ext) in [
            ("foto.PNG", "png"),
            ("foto.Jpeg", "jpg"),
            ("foto.jpg", "jpg"),
            ("anim.gif", "gif"),
            ("x.webp", "webp"),
            ("x.BMP", "bmp"),
            ("x.svg", "svg"),
        ] {
            let path = src.join(file);
            fs::write(&path, format!("dados de {file}")).unwrap();
            let name = import_image_file(&dir, &path).unwrap();
            assert!(name.ends_with(&format!(".{ext}")), "{file} -> {name}");
            assert_eq!(fs::read(dir.join(&name)).unwrap(), fs::read(&path).unwrap());
        }
        // Mesmo conteúdo de outro arquivo: reaproveita.
        fs::write(src.join("copia.png"), "dados de foto.PNG").unwrap();
        let again = import_image_file(&dir, &src.join("copia.png")).unwrap();
        assert_eq!(again, import_image_file(&dir, &src.join("foto.PNG")).unwrap());
        assert_eq!(entries(&dir).len(), 7);

        for file in ["doc.txt", "semextensao", "x.png.exe"] {
            fs::write(src.join(file), "x").unwrap();
            let e = import_image_file(&dir, &src.join(file)).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{file}");
        }
        // Diretório com nome de imagem.
        fs::create_dir(src.join("pasta.png")).unwrap();
        let e = import_image_file(&dir, &src.join("pasta.png")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
        // Inexistente.
        let e = import_image_file(&dir, &src.join("nao-existe.png")).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);

        // Grande demais (arquivo esparso, não ocupa disco).
        let big = src.join("grande.png");
        File::create(&big).unwrap().set_len(MAX_IMAGE_BYTES + 1).unwrap();
        let e = import_image_file(&dir, &big).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::FileTooLarge);
        // No limite exato é aceito.
        File::create(&big).unwrap().set_len(MAX_IMAGE_BYTES).unwrap();
        import_image_file(&dir, &big).unwrap();
        assert_eq!(entries(&dir).len(), 8);
    }

    #[test]
    fn garbage_collection_only_removes_unreferenced_images() {
        let tmp = TempDir::new("gc");
        let dir = tmp.0.join("images");
        let keep_pending = import_image_bytes(&dir, b"pendente", "png").unwrap();
        let keep_done = import_image_bytes(&dir, b"concluida", "jpg").unwrap();
        let orphan1 = import_image_bytes(&dir, b"orfa 1", "png").unwrap();
        let orphan2 = import_image_bytes(&dir, b"orfa 2", "gif").unwrap();

        // Coisas que nunca devem ser apagadas.
        fs::create_dir(dir.join("sub.png")).unwrap();
        fs::write(dir.join("sub.png").join("x.png"), "x").unwrap();
        fs::write(dir.join(format!(".{orphan1}.tmp-1-0")), "parcial").unwrap();
        fs::write(dir.join("notas.txt"), "x").unwrap();
        let outside = tmp.0.join("fora.png");
        fs::write(&outside, "fora").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir.join("link.png")).unwrap();

        let mut list = TaskList::default();
        let a = list.add("a").unwrap();
        let b = list.add("b").unwrap();
        list.set_description(a, &format!("texto\n{}", image_token(&keep_pending)));
        list.set_description(b, &image_token(&keep_done));
        list.set_done(b, true);

        assert_eq!(collect_garbage(&dir, &list).unwrap(), 2);
        let left = entries(&dir);
        assert!(left.contains(&keep_pending) && left.contains(&keep_done), "{left:?}");
        assert!(!left.contains(&orphan1) && !left.contains(&orphan2), "{left:?}");
        assert!(dir.join("sub.png").join("x.png").exists());
        assert!(dir.join(format!(".{orphan1}.tmp-1-0")).exists());
        assert!(dir.join("notas.txt").exists());
        assert!(outside.exists());
        #[cfg(unix)]
        assert!(dir.join("link.png").symlink_metadata().is_ok());

        // Idempotente; diretório ausente não é erro.
        assert_eq!(collect_garbage(&dir, &list).unwrap(), 0);
        assert_eq!(collect_garbage(&tmp.0.join("nao-existe"), &list).unwrap(), 0);

        // Lista vazia: apaga as imagens restantes, só elas.
        assert_eq!(collect_garbage(&dir, &TaskList::default()).unwrap(), 2);
        assert!(dir.join("notas.txt").exists());
    }
}
