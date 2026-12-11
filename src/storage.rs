//! Persistência das atividades em JSON.
//!
//! Arquivo: `$XDG_DATA_HOME/notes-ubuntu/tasks.json` (normalmente
//! `~/.local/share/notes-ubuntu/tasks.json`). A gravação é atômica
//! (arquivo temporário + `fsync` + `rename`), e um arquivo ilegível nunca é
//! sobrescrito: ele é renomeado para `tasks.json.corrupt-<ts>` antes.
//!
//! O tamanho da janela fica em `$XDG_CONFIG_HOME/notes-ubuntu/window.json`
//! (`{"width":..,"height":..}`); um arquivo inválido é só ignorado.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::model::TaskList;

const APP_DIR: &str = "notes-ubuntu";
const FILE_NAME: &str = "tasks.json";
const WINDOW_FILE_NAME: &str = "window.json";

/// `glib::user_data_dir()/notes-ubuntu/tasks.json`.
pub fn data_path() -> PathBuf {
    gtk::glib::user_data_dir().join(APP_DIR).join(FILE_NAME)
}

/// Carrega a lista. Arquivo ausente: lista vazia. Arquivo ilegível ou JSON
/// inválido: o arquivo é renomeado para `<nome>.corrupt-<ts>`, um aviso vai
/// para o stderr e a lista volta vazia. Nunca entra em pânico.
pub fn load(path: &Path) -> TaskList {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return TaskList::default(),
        Err(e) => {
            eprintln!("notes-ubuntu: não foi possível ler {}: {e}", path.display());
            backup_bad_file(path);
            return TaskList::default();
        }
    };
    match serde_json::from_slice::<TaskList>(&bytes) {
        Ok(mut list) => {
            list.normalize();
            list
        }
        Err(e) => {
            eprintln!("notes-ubuntu: JSON inválido em {}: {e}", path.display());
            backup_bad_file(path);
            TaskList::default()
        }
    }
}

/// Grava a lista (JSON formatado) de forma atômica, criando os diretórios.
pub fn save(path: &Path, list: &TaskList) -> io::Result<()> {
    let mut json = serde_json::to_vec_pretty(list).map_err(io::Error::other)?;
    json.push(b'\n');
    write_atomic(path, &json)
}

/// Grava `bytes` em `path` de forma atômica (temporário + `fsync` + `rename`),
/// criando os diretórios.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let tmp = with_suffix(path, ".tmp");
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
        return result;
    }
    // Garante que o rename chegou ao disco (melhor esforço).
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty())
        && let Ok(d) = File::open(dir)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

// ----- tamanho da janela -------------------------------------------------------

/// Tamanho mínimo da janela (abaixo disso o layout quebra).
pub const MIN_WINDOW_SIZE: WindowSize = WindowSize {
    width: 360,
    height: 420,
};
/// Tamanho usado na primeira execução (ou se o arquivo for inválido).
pub const DEFAULT_WINDOW_SIZE: WindowSize = WindowSize {
    width: 420,
    height: 560,
};
/// Limite superior "são" (protege contra um arquivo editado à mão/corrompido).
pub const MAX_WINDOW_SIZE: WindowSize = WindowSize {
    width: 4096,
    height: 4096,
};

/// Tamanho padrão da janela, guardado em `window.json`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSize {
    pub width: i32,
    pub height: i32,
}

impl WindowSize {
    /// Limita a `[MIN_WINDOW_SIZE, MAX_WINDOW_SIZE]` em cada dimensão.
    pub fn clamped(self) -> Self {
        Self {
            width: self.width.clamp(MIN_WINDOW_SIZE.width, MAX_WINDOW_SIZE.width),
            height: self.height.clamp(MIN_WINDOW_SIZE.height, MAX_WINDOW_SIZE.height),
        }
    }
}

/// `glib::user_config_dir()/notes-ubuntu/window.json`.
pub fn window_size_path() -> PathBuf {
    gtk::glib::user_config_dir()
        .join(APP_DIR)
        .join(WINDOW_FILE_NAME)
}

/// Lê o tamanho guardado (já limitado). Arquivo ausente ou inválido:
/// [`DEFAULT_WINDOW_SIZE`] (inválido também gera um aviso no stderr).
pub fn load_window_size(path: &Path) -> WindowSize {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return DEFAULT_WINDOW_SIZE,
        Err(e) => {
            eprintln!("notes-ubuntu: não foi possível ler {}: {e}", path.display());
            return DEFAULT_WINDOW_SIZE;
        }
    };
    parse_window_size(&bytes).unwrap_or_else(|e| {
        eprintln!("notes-ubuntu: tamanho de janela inválido em {}: {e}", path.display());
        DEFAULT_WINDOW_SIZE
    })
}

fn parse_window_size(bytes: &[u8]) -> Result<WindowSize, serde_json::Error> {
    serde_json::from_slice::<WindowSize>(bytes).map(WindowSize::clamped)
}

/// Grava o tamanho (limitado) de forma atômica.
pub fn save_window_size(path: &Path, size: WindowSize) -> io::Result<()> {
    let mut json = serde_json::to_vec(&size.clamped()).map_err(io::Error::other)?;
    json.push(b'\n');
    write_atomic(path, &json)
}

/// Renomeia o arquivo ruim para `<nome>.corrupt-<ts>` (com `-N` se já existir).
fn backup_bad_file(path: &Path) {
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = format!(".corrupt-{ts}");
    let mut target = with_suffix(path, &base);
    let mut n = 1;
    while target.exists() {
        target = with_suffix(path, &format!("{base}-{n}"));
        n += 1;
    }
    match fs::rename(path, &target) {
        Ok(()) => eprintln!(
            "notes-ubuntu: arquivo com problema guardado em {}; começando com lista vazia",
            target.display()
        ),
        Err(e) => eprintln!(
            "notes-ubuntu: não foi possível renomear {} para {}: {e}",
            path.display(),
            target.display()
        ),
    }
}

/// `path` com `suffix` anexado ao nome do arquivo (`tasks.json` -> `tasks.json.tmp`).
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name: OsString = path
        .file_name()
        .map(OsString::from)
        .unwrap_or_else(|| OsString::from(FILE_NAME));
    name.push(suffix);
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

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
                "notes-ubuntu-test-{}-{}-{}-{}",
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

    #[test]
    fn data_path_ends_with_app_file() {
        assert!(data_path().ends_with("notes-ubuntu/tasks.json"));
    }

    #[test]
    fn roundtrip_creates_dirs() {
        let tmp = TempDir::new("roundtrip");
        let path = tmp.0.join("a").join("b").join("tasks.json");
        let mut list = TaskList::default();
        let a = list.add("primeira").unwrap();
        list.add("segunda").unwrap();
        list.set_done(a, true);

        save(&path, &list).unwrap();
        assert_eq!(entries(path.parent().unwrap()), ["tasks.json"]);
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\n  \"version\": 2"), "não é JSON formatado: {text}");

        let loaded = load(&path);
        assert_eq!(loaded, list);

        // Sobrescrever também funciona.
        let mut list2 = loaded.clone();
        list2.add("terceira").unwrap();
        save(&path, &list2).unwrap();
        assert_eq!(load(&path), list2);
        assert_eq!(entries(path.parent().unwrap()), ["tasks.json"]);
    }

    #[test]
    fn missing_file_gives_empty_list() {
        let tmp = TempDir::new("missing");
        let path = tmp.0.join("tasks.json");
        let list = load(&path);
        assert!(list.is_empty());
        assert!(entries(&tmp.0).is_empty());
    }

    #[test]
    fn corrupt_file_is_backed_up() {
        let tmp = TempDir::new("corrupt");
        let path = tmp.0.join("tasks.json");
        fs::write(&path, b"{ isto nao e json").unwrap();

        let list = load(&path);
        assert!(list.is_empty());
        assert!(!path.exists());
        let files = entries(&tmp.0);
        assert_eq!(files.len(), 1);
        assert!(files[0].starts_with("tasks.json.corrupt-"), "{files:?}");
        let backup = tmp.0.join(&files[0]);
        assert_eq!(fs::read(&backup).unwrap(), b"{ isto nao e json");

        // Segundo arquivo ruim no mesmo segundo não sobrescreve o backup anterior.
        fs::write(&path, b"\xff\xfe lixo").unwrap();
        assert!(load(&path).is_empty());
        assert!(!path.exists());
        let files = entries(&tmp.0);
        assert_eq!(files.len(), 2, "{files:?}");
        assert!(files.iter().all(|f| f.starts_with("tasks.json.corrupt-")));
    }

    #[test]
    fn load_normalizes_stale_next_id() {
        let tmp = TempDir::new("stale");
        let path = tmp.0.join("tasks.json");
        fs::write(
            &path,
            r#"{"next_id": 2, "pending": [{"id": 7, "text": "a", "created_at": 1}], "done": []}"#,
        )
        .unwrap();
        let mut list = load(&path);
        assert_eq!(list.add("b"), Some(8));
    }

    #[test]
    fn version_1_file_loads_and_resaves_as_version_2() {
        let tmp = TempDir::new("v1");
        let path = tmp.0.join("tasks.json");
        let v1 = r#"{
  "version": 1,
  "next_id": 3,
  "pending": [
    {"id": 1, "text": "pendente", "created_at": 10, "completed_at": null}
  ],
  "done": [
    {"id": 2, "text": "feita", "created_at": 11, "completed_at": 12}
  ]
}
"#;
        fs::write(&path, v1).unwrap();
        let mut list = load(&path);
        assert_eq!(entries(&tmp.0), ["tasks.json"], "não pode virar backup");
        assert_eq!(list.pending()[0].text, "pendente");
        assert_eq!(list.done()[0].completed_at, Some(12));
        assert_eq!(list.pending()[0].priority, crate::model::Priority::Baixa);
        assert!(list.categories().is_empty());

        save(&path, &list).unwrap();
        let v: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(v["version"], 2);
        assert_eq!(v["pending"][0]["priority"], "baixa");
        assert!(v["pending"][0].get("description").is_none());
        assert_eq!(load(&path), list);

        // Os campos novos sobrevivem a salvar/carregar.
        let id = list.pending()[0].id;
        list.set_category(id, Some("Casa"));
        list.set_due(id, Some("2026-12-25"));
        list.set_description(id, "texto\n![imagem](abc.png)");
        save(&path, &list).unwrap();
        assert_eq!(load(&path), list);
    }

    #[test]
    fn window_size_path_ends_with_app_file() {
        assert!(window_size_path().ends_with("notes-ubuntu/window.json"));
    }

    #[test]
    fn window_size_clamps() {
        let s = |width, height| WindowSize { width, height };
        assert_eq!(s(500, 600).clamped(), s(500, 600));
        assert_eq!(s(100, 100).clamped(), MIN_WINDOW_SIZE);
        assert_eq!(s(-5, 0).clamped(), MIN_WINDOW_SIZE);
        assert_eq!(s(99_999, 500).clamped(), s(MAX_WINDOW_SIZE.width, 500));
        assert_eq!(s(400, i32::MAX).clamped(), s(400, MAX_WINDOW_SIZE.height));
        assert_eq!(DEFAULT_WINDOW_SIZE.clamped(), DEFAULT_WINDOW_SIZE);
    }

    #[test]
    fn window_size_parse() {
        let s = |width, height| WindowSize { width, height };
        assert_eq!(parse_window_size(br#"{"width":500,"height":700}"#).unwrap(), s(500, 700));
        assert_eq!(parse_window_size(br#"{"width":10,"height":9000}"#).unwrap(), s(360, 4096));
        // Campos extras são ignorados.
        assert_eq!(
            parse_window_size(br#"{"width":500,"height":700,"x":1}"#).unwrap(),
            s(500, 700)
        );
        assert!(parse_window_size(b"").is_err());
        assert!(parse_window_size(br#"{"width":500}"#).is_err());
        assert!(parse_window_size(br#"{"width":"500","height":700}"#).is_err());
        assert!(parse_window_size(br#"{"width":1e99,"height":700}"#).is_err());
    }

    #[test]
    fn window_size_roundtrip_and_fallbacks() {
        let tmp = TempDir::new("winsize");
        let path = tmp.0.join("cfg").join("window.json");
        assert_eq!(load_window_size(&path), DEFAULT_WINDOW_SIZE);

        let size = WindowSize { width: 640, height: 480 };
        save_window_size(&path, size).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "{\"width\":640,\"height\":480}\n");
        assert_eq!(load_window_size(&path), size);
        assert_eq!(entries(path.parent().unwrap()), ["window.json"]);

        // Inválido: tamanho padrão, e o arquivo não é renomeado.
        fs::write(&path, b"lixo").unwrap();
        assert_eq!(load_window_size(&path), DEFAULT_WINDOW_SIZE);
        assert!(path.exists());

        // Salvar limita.
        save_window_size(&path, WindowSize { width: 1, height: 1 }).unwrap();
        assert_eq!(load_window_size(&path), MIN_WINDOW_SIZE);
    }
}
