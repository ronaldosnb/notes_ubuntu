//! Persistência das atividades em JSON.
//!
//! Arquivo: `$XDG_DATA_HOME/notes-ubuntu/tasks.json` (normalmente
//! `~/.local/share/notes-ubuntu/tasks.json`). A gravação é atômica
//! (arquivo temporário + `fsync` + `rename`), e um arquivo ilegível nunca é
//! sobrescrito: ele é renomeado para `tasks.json.corrupt-<ts>` antes.
#![allow(dead_code)] // parte da API ainda não é usada pelo main.rs

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::model::TaskList;

const APP_DIR: &str = "notes-ubuntu";
const FILE_NAME: &str = "tasks.json";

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
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::create_dir_all(dir)?;
    }
    let mut json = serde_json::to_vec_pretty(list).map_err(io::Error::other)?;
    json.push(b'\n');

    let tmp = with_suffix(path, ".tmp");
    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(&json)?;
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
        assert!(text.contains("\n  \"version\": 1"), "não é JSON formatado: {text}");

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
}
