//! Configuração do GNOME por usuário: ativa a extensão do ícone da barra
//! superior e registra o atalho global (Super+Alt+N).
//!
//! Um pacote (.deb) não pode mexer nas configurações de cada usuário, então o
//! próprio app faz isso na primeira execução da instância primária e grava o
//! marcador `$XDG_CONFIG_HOME/notes-ubuntu/setup.json` (`{"version":1}`).
//! Com o marcador presente nada é refeito: se o usuário apagou o atalho ou
//! desativou a extensão de propósito, a escolha dele é respeitada.
//! `notes-ubuntu --setup` força a configuração e `--cleanup` a desfaz.
//!
//! Tudo passa por `gio::Settings` (o mesmo que `gsettings`); sem o esquema do
//! GNOME instalado (outro desktop) cada passo é só ignorado.
//!
//! Variáveis de ambiente:
//! - `NOTES_UBUNTU_SHORTCUT` atalho a registrar (padrão `<Super><Alt>n`);
//! - `NOTES_UBUNTU_SETUP`    caminho completo do marcador (testes).

use std::ffi::OsStr;
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use gtk::gio::prelude::*;
use gtk::{gio, glib};
use serde::{Deserialize, Serialize};

pub const EXTENSION_UUID: &str = "notes-ubuntu@ronaldosnb.github.io";
pub const SHORTCUT_NAME: &str = "Notes Ubuntu";
pub const DEFAULT_BINDING: &str = "<Super><Alt>n";
pub const SHORTCUT_ENV: &str = "NOTES_UBUNTU_SHORTCUT";
pub const MARKER_ENV: &str = "NOTES_UBUNTU_SETUP";
/// Versão atual da configuração; um marcador mais antigo refaz a configuração.
pub const MARKER_VERSION: u32 = 1;

const BIN_NAME: &str = "notes-ubuntu";
const APP_DIR: &str = "notes-ubuntu";
const MARKER_FILE_NAME: &str = "setup.json";

const SHELL_SCHEMA: &str = "org.gnome.shell";
const ENABLED_KEY: &str = "enabled-extensions";
const DISABLED_KEY: &str = "disabled-extensions";
const DISABLE_USER_KEY: &str = "disable-user-extensions";

const MEDIA_KEYS_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys";
const CUSTOM_KEY: &str = "custom-keybindings";
const ITEM_SCHEMA: &str = "org.gnome.settings-daemon.plugins.media-keys.custom-keybinding";
const ITEM_KEYS: [&str; 3] = ["name", "command", "binding"];
const BASE_PATH: &str = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/";

// ----- extensão ----------------------------------------------------------------

/// Resultado de [`enable_extension`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionEnabled {
    /// Esquema `org.gnome.shell` ausente (não é GNOME): nada feito.
    Unavailable,
    /// O uuid já estava em `enabled-extensions`.
    AlreadyEnabled,
    /// O uuid foi acrescentado agora a `enabled-extensions`.
    Enabled,
}

/// Resultado de [`disable_extension`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExtensionDisabled {
    Unavailable,
    NotEnabled,
    Disabled,
}

/// Põe o uuid em `org.gnome.shell enabled-extensions` e o tira de
/// `disabled-extensions`, preservando as demais extensões.
pub fn enable_extension() -> Result<ExtensionEnabled, String> {
    let Some(settings) = settings_for(SHELL_SCHEMA, &[ENABLED_KEY, DISABLED_KEY]) else {
        return Ok(ExtensionEnabled::Unavailable);
    };
    let enabled = strv(&settings, ENABLED_KEY);
    let was_enabled = enabled.iter().any(|u| u == EXTENSION_UUID);
    if let Some(list) = with_item(&enabled, EXTENSION_UUID) {
        set_strv(&settings, ENABLED_KEY, &list)?;
    }
    if let Some(list) = without_item(&strv(&settings, DISABLED_KEY), EXTENSION_UUID) {
        set_strv(&settings, DISABLED_KEY, &list)?;
    }
    if has_key(SHELL_SCHEMA, DISABLE_USER_KEY) && settings.boolean(DISABLE_USER_KEY) {
        eprintln!(
            "notes-ubuntu: aviso: as extensões de usuário estão desligadas \
             (org.gnome.shell disable-user-extensions); ative-as no app Extensões."
        );
    }
    Ok(if was_enabled {
        ExtensionEnabled::AlreadyEnabled
    } else {
        ExtensionEnabled::Enabled
    })
}

/// Tira o uuid de `enabled-extensions`, preservando as demais extensões.
pub fn disable_extension() -> Result<ExtensionDisabled, String> {
    let Some(settings) = settings_for(SHELL_SCHEMA, &[ENABLED_KEY]) else {
        return Ok(ExtensionDisabled::Unavailable);
    };
    match without_item(&strv(&settings, ENABLED_KEY), EXTENSION_UUID) {
        Some(list) => {
            set_strv(&settings, ENABLED_KEY, &list)?;
            Ok(ExtensionDisabled::Disabled)
        }
        None => Ok(ExtensionDisabled::NotEnabled),
    }
}

/// `list` com `item` exatamente uma vez (no fim, se faltava; duplicatas
/// removidas). `None` se nada muda.
fn with_item(list: &[String], item: &str) -> Option<Vec<String>> {
    match list.iter().filter(|s| *s == item).count() {
        1 => None,
        0 => {
            let mut new = list.to_vec();
            new.push(item.to_owned());
            Some(new)
        }
        _ => {
            let mut seen = false;
            Some(
                list.iter()
                    .filter(|s| *s != item || !std::mem::replace(&mut seen, true))
                    .cloned()
                    .collect(),
            )
        }
    }
}

/// `list` sem nenhuma ocorrência de `item`. `None` se nada muda.
fn without_item(list: &[String], item: &str) -> Option<Vec<String>> {
    list.iter()
        .any(|s| s == item)
        .then(|| list.iter().filter(|s| *s != item).cloned().collect())
}

// ----- atalho de teclado -------------------------------------------------------

/// Resultado de [`register_shortcut`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutRegistered {
    /// Esquema do gnome-settings-daemon ausente: nada feito.
    Unavailable,
    /// Entrada nova no caminho dado.
    Created(String),
    /// Entrada existente (mesmo nome) atualizada no lugar.
    Updated(String),
}

/// Uma entrada de `custom-keybindings` já lida.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    path: String,
    name: String,
    binding: String,
}

/// O que [`register_shortcut`] vai gravar.
#[derive(Debug, PartialEq, Eq)]
struct ShortcutPlan {
    path: String,
    /// Nova lista `custom-keybindings` (`None` = atualização no lugar).
    new_list: Option<Vec<String>>,
    /// Nomes de outras entradas que já usam o mesmo atalho.
    conflicts: Vec<String>,
}

fn plan_shortcut(paths: &[String], entries: &[Entry], name: &str, binding: &str) -> ShortcutPlan {
    let ours = entries.iter().find(|e| e.name == name);
    let conflicts = entries
        .iter()
        .filter(|e| e.name != name && e.binding == binding)
        .map(|e| {
            if e.name.is_empty() {
                e.path.clone()
            } else {
                e.name.clone()
            }
        })
        .collect();
    match ours {
        Some(entry) => ShortcutPlan {
            path: entry.path.clone(),
            new_list: None,
            conflicts,
        },
        None => {
            let path = free_custom_path(paths);
            let mut new_list = paths.to_vec();
            new_list.push(path.clone());
            ShortcutPlan {
                path,
                new_list: Some(new_list),
                conflicts,
            }
        }
    }
}

/// Primeiro `.../custom-keybindings/customN/` que não está em `paths`.
fn free_custom_path(paths: &[String]) -> String {
    (0..)
        .map(|n| format!("{BASE_PATH}custom{n}/"))
        .find(|p| !paths.contains(p))
        .expect("sempre há um customN livre")
}

/// Caminho aceito por `g_settings_new_with_path` (senão ele aborta).
fn valid_settings_path(path: &str) -> bool {
    path.starts_with('/') && path.ends_with('/') && !path.contains("//")
}

/// Lê nome e atalho de cada entrada (caminhos inválidos são ignorados).
fn read_entries(paths: &[String]) -> Vec<Entry> {
    paths
        .iter()
        .filter(|p| valid_settings_path(p))
        .map(|p| {
            let item = gio::Settings::with_path(ITEM_SCHEMA, p);
            Entry {
                path: p.clone(),
                name: item.string("name").into(),
                binding: item.string("binding").into(),
            }
        })
        .collect()
}

/// `custom-keybindings`, se o esquema da lista e o das entradas estão instalados.
fn media_keys_settings() -> Option<gio::Settings> {
    let item = lookup_schema(ITEM_SCHEMA)?;
    if !ITEM_KEYS.iter().all(|k| item.has_key(k)) {
        return None;
    }
    settings_for(MEDIA_KEYS_SCHEMA, &[CUSTOM_KEY])
}

/// Cria ou atualiza o atalho personalizado "Notes Ubuntu" (mesma lógica de
/// `scripts/gnome_shortcut.py`): atualiza no lugar a entrada com esse nome ou
/// usa o primeiro `customN` livre; preenche a entrada antes de incluí-la na
/// lista e preserva os demais atalhos. Avisa no stderr se o atalho já é
/// usado por outra entrada.
pub fn register_shortcut(command: &str, binding: &str) -> Result<ShortcutRegistered, String> {
    let Some(media) = media_keys_settings() else {
        return Ok(ShortcutRegistered::Unavailable);
    };
    let paths = strv(&media, CUSTOM_KEY);
    let plan = plan_shortcut(&paths, &read_entries(&paths), SHORTCUT_NAME, binding);
    for other in &plan.conflicts {
        eprintln!("notes-ubuntu: aviso: o atalho {binding} já é usado por \"{other}\"");
    }
    // Preenche a entrada antes de incluí-la na lista para que o
    // settings-daemon nunca veja uma entrada incompleta.
    let item = gio::Settings::with_path(ITEM_SCHEMA, &plan.path);
    for (key, value) in [("name", SHORTCUT_NAME), ("command", command), ("binding", binding)] {
        item.set_string(key, value)
            .map_err(|e| format!("não foi possível gravar {ITEM_SCHEMA}:{} {key}: {e}", plan.path))?;
    }
    match plan.new_list {
        Some(list) => {
            set_strv(&media, CUSTOM_KEY, &list)?;
            Ok(ShortcutRegistered::Created(plan.path))
        }
        None => Ok(ShortcutRegistered::Updated(plan.path)),
    }
}

/// Remove da lista as entradas chamadas "Notes Ubuntu" (e limpa seus campos).
/// Devolve os caminhos removidos (`None` = esquema ausente).
pub fn remove_shortcut() -> Result<Option<Vec<String>>, String> {
    let Some(media) = media_keys_settings() else {
        return Ok(None);
    };
    let paths = strv(&media, CUSTOM_KEY);
    let ours: Vec<String> = read_entries(&paths)
        .into_iter()
        .filter(|e| e.name == SHORTCUT_NAME)
        .map(|e| e.path)
        .collect();
    if ours.is_empty() {
        return Ok(Some(ours));
    }
    let rest: Vec<String> = paths.iter().filter(|p| !ours.contains(p)).cloned().collect();
    set_strv(&media, CUSTOM_KEY, &rest)?;
    for path in &ours {
        let item = gio::Settings::with_path(ITEM_SCHEMA, path);
        for key in ITEM_KEYS {
            item.reset(key);
        }
    }
    Ok(Some(ours))
}

/// Atalho a registrar: `NOTES_UBUNTU_SHORTCUT`, se definido e não vazio.
pub fn binding_from_env() -> String {
    std::env::var(SHORTCUT_ENV)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_BINDING.to_owned())
}

/// Comando do atalho: `<binário> --toggle`, com o caminho entre aspas (para
/// `g_shell_parse_argv`) só quando preciso.
pub fn toggle_command(exe: &Path) -> String {
    let bytes = exe.as_os_str().as_bytes();
    let plain = !bytes.is_empty()
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || b"_./+-".contains(b));
    let quoted = if plain {
        exe.to_string_lossy().into_owned()
    } else {
        glib::shell_quote(exe).to_string_lossy().into_owned()
    };
    format!("{quoted} --toggle")
}

/// Caminho do binário para o atalho: o executável atual (sem o sufixo
/// " (deleted)" de quando ele foi substituído por uma atualização) ou, se ele
/// não existe mais, `~/.local/bin/notes-ubuntu` ou `/usr/bin/notes-ubuntu`.
/// Um binário em `target/` do cargo também vale (execução de desenvolvimento).
pub fn app_executable() -> PathBuf {
    let candidates = [
        glib::home_dir().join(".local/bin").join(BIN_NAME),
        Path::new("/usr/bin").join(BIN_NAME),
    ];
    resolve_exe(std::env::current_exe().ok(), &candidates, |p| p.is_file())
}

fn resolve_exe(
    current: Option<PathBuf>,
    candidates: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let current = current.map(strip_deleted);
    if let Some(path) = current.as_ref().filter(|p| exists(p)) {
        return path.clone();
    }
    candidates
        .iter()
        .find(|p| exists(p))
        .cloned()
        .or(current)
        .unwrap_or_else(|| PathBuf::from(BIN_NAME))
}

/// Tira o " (deleted)" que o Linux põe em /proc/self/exe de um binário apagado.
fn strip_deleted(path: PathBuf) -> PathBuf {
    const SUFFIX: &[u8] = b" (deleted)";
    let bytes = path.as_os_str().as_bytes();
    match bytes.strip_suffix(SUFFIX) {
        Some(rest) => PathBuf::from(OsStr::from_bytes(rest)),
        None => path,
    }
}

// ----- marcador de primeira execução -------------------------------------------

#[derive(Debug, Serialize, Deserialize)]
struct Marker {
    version: u32,
}

/// `NOTES_UBUNTU_SETUP` ou `glib::user_config_dir()/notes-ubuntu/setup.json`.
pub fn marker_path() -> PathBuf {
    match std::env::var_os(MARKER_ENV) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => glib::user_config_dir().join(APP_DIR).join(MARKER_FILE_NAME),
    }
}

/// Versão gravada no marcador (`None` = JSON inválido).
fn parse_marker(bytes: &[u8]) -> Option<u32> {
    serde_json::from_slice::<Marker>(bytes).ok().map(|m| m.version)
}

/// A configuração automática deve rodar? Sim sem marcador, com marcador
/// inválido ou de versão anterior. Marcador ilegível (permissão etc.): não,
/// para não refazer o que o usuário pode ter desfeito.
fn needs_setup(marker: &Path) -> bool {
    let bytes = match fs::read(marker) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return true,
        Err(e) => {
            eprintln!("notes-ubuntu: não foi possível ler {}: {e}", marker.display());
            return false;
        }
    };
    match parse_marker(&bytes) {
        Some(version) => version < MARKER_VERSION,
        None => {
            eprintln!(
                "notes-ubuntu: marcador inválido em {}; refazendo a configuração",
                marker.display()
            );
            true
        }
    }
}

fn write_marker(marker: &Path) -> io::Result<()> {
    let mut json = serde_json::to_vec(&Marker {
        version: MARKER_VERSION,
    })
    .map_err(io::Error::other)?;
    json.push(b'\n');
    crate::storage::write_atomic(marker, &json)
}

// ----- primeira execução e linha de comando -------------------------------------

/// Na instância primária: se ainda não há marcador (ou é antigo), ativa a
/// extensão, registra o atalho e grava o marcador. Se a extensão foi ativada
/// agora, manda uma notificação pedindo novo login. Erros só vão para o log.
pub fn first_run(app: &impl IsA<gio::Application>) {
    let marker = marker_path();
    if !needs_setup(&marker) {
        return;
    }
    let binding = binding_from_env();
    let extension = enable_extension();
    let shortcut = register_shortcut(&toggle_command(&app_executable()), &binding);
    if let Err(e) = &extension {
        eprintln!("notes-ubuntu: não foi possível ativar a extensão {EXTENSION_UUID}: {e}");
    }
    if let Err(e) = &shortcut {
        eprintln!("notes-ubuntu: não foi possível registrar o atalho {binding}: {e}");
    }
    // Com erro, o marcador não é gravado e a configuração é tentada de novo
    // na próxima inicialização (os dois passos são idempotentes).
    if extension.is_ok() && shortcut.is_ok() {
        match write_marker(&marker) {
            Ok(()) => eprintln!(
                "notes-ubuntu: configuração inicial do GNOME feita ({})",
                marker.display()
            ),
            Err(e) => eprintln!(
                "notes-ubuntu: não foi possível gravar {}: {e}",
                marker.display()
            ),
        }
    }
    if extension == Ok(ExtensionEnabled::Enabled) {
        let shortcut_ok = matches!(
            shortcut,
            Ok(ShortcutRegistered::Created(_) | ShortcutRegistered::Updated(_))
        );
        let notification = gio::Notification::new("Notes Ubuntu instalado");
        notification.set_body(Some(&notification_body(&binding, shortcut_ok)));
        app.send_notification(Some("first-run-setup"), &notification);
    }
}

fn notification_body(binding: &str, shortcut_ok: bool) -> String {
    let mut body =
        String::from("Saia da sessão e entre novamente para ver o ícone na barra superior.");
    if shortcut_ok {
        let label = if binding == DEFAULT_BINDING {
            "Super+Alt+N"
        } else {
            binding
        };
        body.push_str(&format!(" O atalho {label} já funciona."));
    }
    body
}

/// `notes-ubuntu --setup`: ativa a extensão, registra o atalho e grava o
/// marcador, sem iniciar a interface.
pub fn cli_setup() -> glib::ExitCode {
    let mut ok = true;
    let binding = binding_from_env();

    match enable_extension() {
        Ok(ExtensionEnabled::Enabled) => println!(
            "Extensão {EXTENSION_UUID}: ativada (o ícone aparece após sair da sessão e entrar novamente)"
        ),
        Ok(ExtensionEnabled::AlreadyEnabled) => {
            println!("Extensão {EXTENSION_UUID}: já estava ativada")
        }
        Ok(ExtensionEnabled::Unavailable) => {
            println!("Extensão {EXTENSION_UUID}: GNOME Shell não encontrado; ignorada")
        }
        Err(e) => {
            eprintln!("erro: não foi possível ativar a extensão {EXTENSION_UUID}: {e}");
            ok = false;
        }
    }

    let command = toggle_command(&app_executable());
    match register_shortcut(&command, &binding) {
        Ok(ShortcutRegistered::Created(path)) => {
            println!("Atalho {binding}: registrado em {path} (comando: {command})")
        }
        Ok(ShortcutRegistered::Updated(path)) => {
            println!("Atalho {binding}: atualizado em {path} (comando: {command})")
        }
        Ok(ShortcutRegistered::Unavailable) => {
            println!("Atalho {binding}: configurações de teclado do GNOME não encontradas; ignorado")
        }
        Err(e) => {
            eprintln!("erro: não foi possível registrar o atalho {binding}: {e}");
            ok = false;
        }
    }

    // Garante que as gravações chegaram ao dconf antes de sair.
    gio::Settings::sync();

    if !ok {
        return glib::ExitCode::FAILURE;
    }
    let marker = marker_path();
    if let Err(e) = write_marker(&marker) {
        eprintln!("erro: não foi possível gravar {}: {e}", marker.display());
        return glib::ExitCode::FAILURE;
    }
    println!("Configuração registrada em {}", marker.display());
    glib::ExitCode::SUCCESS
}

/// `notes-ubuntu --cleanup`: remove o atalho, desativa a extensão e apaga o
/// marcador. Os dados do usuário (`kept`: rótulo e caminho) não são tocados.
pub fn cli_cleanup(kept: &[(&str, PathBuf)]) -> glib::ExitCode {
    let mut ok = true;

    match remove_shortcut() {
        Ok(Some(paths)) if paths.is_empty() => {
            println!("Atalho \"{SHORTCUT_NAME}\": não encontrado")
        }
        Ok(Some(paths)) => println!("Atalho \"{SHORTCUT_NAME}\": removido ({})", paths.join(", ")),
        Ok(None) => println!("Atalho: configurações de teclado do GNOME não encontradas; ignorado"),
        Err(e) => {
            eprintln!("erro: não foi possível remover o atalho \"{SHORTCUT_NAME}\": {e}");
            ok = false;
        }
    }

    match disable_extension() {
        Ok(ExtensionDisabled::Disabled) => println!("Extensão {EXTENSION_UUID}: desativada"),
        Ok(ExtensionDisabled::NotEnabled) => {
            println!("Extensão {EXTENSION_UUID}: não estava ativada")
        }
        Ok(ExtensionDisabled::Unavailable) => {
            println!("Extensão {EXTENSION_UUID}: GNOME Shell não encontrado; ignorada")
        }
        Err(e) => {
            eprintln!("erro: não foi possível desativar a extensão {EXTENSION_UUID}: {e}");
            ok = false;
        }
    }

    gio::Settings::sync();

    let marker = marker_path();
    match fs::remove_file(&marker) {
        Ok(()) => println!("Marcador {} apagado", marker.display()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => {
            eprintln!("erro: não foi possível apagar {}: {e}", marker.display());
            ok = false;
        }
    }

    println!("Seus dados foram mantidos:");
    for (label, path) in kept {
        println!("  {label}: {}", path.display());
    }

    if ok {
        glib::ExitCode::SUCCESS
    } else {
        glib::ExitCode::FAILURE
    }
}

// ----- auxiliares de gio::Settings ---------------------------------------------

fn lookup_schema(id: &str) -> Option<gio::SettingsSchema> {
    gio::SettingsSchemaSource::default()?.lookup(id, true)
}

fn has_key(schema: &str, key: &str) -> bool {
    lookup_schema(schema).is_some_and(|s| s.has_key(key))
}

/// `gio::Settings` do esquema, se ele estiver instalado com todas as `keys`
/// (`Settings::new` aborta o processo com esquema/chave desconhecidos).
fn settings_for(schema: &str, keys: &[&str]) -> Option<gio::Settings> {
    let found = lookup_schema(schema)?;
    keys.iter()
        .all(|k| found.has_key(k))
        .then(|| gio::Settings::new(schema))
}

fn strv(settings: &gio::Settings, key: &str) -> Vec<String> {
    settings.strv(key).iter().map(|s| s.to_string()).collect()
}

fn set_strv(settings: &gio::Settings, key: &str, list: &[String]) -> Result<(), String> {
    let refs: Vec<&str> = list.iter().map(String::as_str).collect();
    settings.set_strv(key, refs.as_slice()).map_err(|e| {
        let schema = settings.schema_id().map(|s| s.to_string()).unwrap_or_default();
        format!("não foi possível gravar {schema} {key}: {e}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    fn custom(n: u32) -> String {
        format!("{BASE_PATH}custom{n}/")
    }

    fn entry(path: &str, name: &str, binding: &str) -> Entry {
        Entry {
            path: path.to_owned(),
            name: name.to_owned(),
            binding: binding.to_owned(),
        }
    }

    #[test]
    fn with_item_appends_once_and_preserves_others() {
        let list = strings(&["a@x", "b@y"]);
        assert_eq!(with_item(&list, "u"), Some(strings(&["a@x", "b@y", "u"])));
        assert_eq!(with_item(&strings(&["a@x", "u", "b@y"]), "u"), None);
        assert_eq!(with_item(&[], "u"), Some(strings(&["u"])));
    }

    #[test]
    fn with_item_dedupes() {
        let list = strings(&["u", "a", "u", "b", "u"]);
        assert_eq!(with_item(&list, "u"), Some(strings(&["u", "a", "b"])));
    }

    #[test]
    fn without_item_removes_all_and_preserves_others() {
        let list = strings(&["a", "u", "b", "u"]);
        assert_eq!(without_item(&list, "u"), Some(strings(&["a", "b"])));
        assert_eq!(without_item(&strings(&["a", "b"]), "u"), None);
        assert_eq!(without_item(&[], "u"), None);
    }

    #[test]
    fn free_custom_path_skips_used_ones() {
        assert_eq!(free_custom_path(&[]), custom(0));
        assert_eq!(free_custom_path(&[custom(0), custom(1)]), custom(2));
        assert_eq!(free_custom_path(&[custom(1), custom(2)]), custom(0));
        let odd = vec!["/outro/caminho/".to_owned(), custom(0)];
        assert_eq!(free_custom_path(&odd), custom(1));
    }

    #[test]
    fn plan_creates_new_entry_preserving_list() {
        let paths = vec![custom(0), custom(1)];
        let entries = [
            entry(&custom(0), "Terminal", "<Super>t"),
            entry(&custom(1), "Outro", "<Super><Alt>n"),
        ];
        let plan = plan_shortcut(&paths, &entries, SHORTCUT_NAME, DEFAULT_BINDING);
        assert_eq!(plan.path, custom(2));
        assert_eq!(plan.new_list, Some(vec![custom(0), custom(1), custom(2)]));
        assert_eq!(plan.conflicts, vec!["Outro".to_owned()]);
    }

    #[test]
    fn plan_updates_existing_entry_in_place() {
        let paths = vec![custom(0), custom(3), custom(1)];
        let entries = [
            entry(&custom(0), "Terminal", "<Super>t"),
            entry(&custom(3), SHORTCUT_NAME, "<Super>F9"),
            entry(&custom(1), "", DEFAULT_BINDING),
        ];
        let plan = plan_shortcut(&paths, &entries, SHORTCUT_NAME, DEFAULT_BINDING);
        assert_eq!(plan.path, custom(3));
        assert_eq!(plan.new_list, None);
        // Entrada sem nome: identificada pelo caminho.
        assert_eq!(plan.conflicts, vec![custom(1)]);
    }

    #[test]
    fn settings_path_validation() {
        assert!(valid_settings_path(&custom(0)));
        assert!(!valid_settings_path(""));
        assert!(!valid_settings_path("sem/barra/"));
        assert!(!valid_settings_path("/sem/barra/final"));
        assert!(!valid_settings_path("/barra//dupla/"));
    }

    #[test]
    fn marker_parse_and_version() {
        assert_eq!(parse_marker(br#"{"version":1}"#), Some(1));
        assert_eq!(parse_marker(br#"{"version":2,"extra":true}"#), Some(2));
        assert_eq!(parse_marker(b"{}"), None);
        assert_eq!(parse_marker(b"lixo"), None);
        assert_eq!(parse_marker(br#"{"version":-1}"#), None);
    }

    #[test]
    fn needs_setup_follows_marker() {
        let dir = std::env::temp_dir().join(format!(
            "notes-ubuntu-setup-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let marker = dir.join("sub").join(MARKER_FILE_NAME);
        assert!(needs_setup(&marker));
        write_marker(&marker).unwrap();
        assert_eq!(
            parse_marker(&fs::read(&marker).unwrap()),
            Some(MARKER_VERSION)
        );
        assert!(!needs_setup(&marker));
        fs::write(&marker, br#"{"version":0}"#).unwrap();
        assert!(needs_setup(&marker));
        fs::write(&marker, br#"{"version":99}"#).unwrap();
        assert!(!needs_setup(&marker));
        fs::write(&marker, b"corrompido").unwrap();
        assert!(needs_setup(&marker));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn toggle_command_quotes_only_when_needed() {
        assert_eq!(
            toggle_command(Path::new("/usr/bin/notes-ubuntu")),
            "/usr/bin/notes-ubuntu --toggle"
        );
        let cmd = toggle_command(Path::new("/home/a b/it's/notes-ubuntu"));
        let argv = glib::shell_parse_argv(&cmd).unwrap();
        let argv: Vec<String> = argv
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(argv, ["/home/a b/it's/notes-ubuntu", "--toggle"]);
    }

    #[test]
    fn resolve_exe_prefers_current_then_installed() {
        let local = PathBuf::from("/home/u/.local/bin/notes-ubuntu");
        let usr = PathBuf::from("/usr/bin/notes-ubuntu");
        let candidates = [local.clone(), usr.clone()];

        // Binário substituído por uma atualização: mesmo caminho, sem o sufixo.
        let deleted = PathBuf::from("/usr/bin/notes-ubuntu (deleted)");
        let got = resolve_exe(Some(deleted), &candidates, |p| p == usr);
        assert_eq!(got, usr);

        // Execução de desenvolvimento: usa o binário do cargo.
        let dev = PathBuf::from("/src/notes_ubuntu/target/debug/notes-ubuntu");
        let got = resolve_exe(Some(dev.clone()), &candidates, |_| true);
        assert_eq!(got, dev);

        // Binário atual sumiu de vez: cai para o instalado.
        let gone = PathBuf::from("/tmp/velho/notes-ubuntu (deleted)");
        let got = resolve_exe(Some(gone), &candidates, |p| p == usr);
        assert_eq!(got, usr);
        let got = resolve_exe(None, &candidates, |p| p == local);
        assert_eq!(got, local);

        // Nada existe: o próprio caminho (sem sufixo) ou o nome do binário.
        let gone = PathBuf::from("/x/notes-ubuntu (deleted)");
        let got = resolve_exe(Some(gone), &candidates, |_| false);
        assert_eq!(got, PathBuf::from("/x/notes-ubuntu"));
        assert_eq!(
            resolve_exe(None, &candidates, |_| false),
            PathBuf::from(BIN_NAME)
        );
    }

    #[test]
    fn notification_body_mentions_shortcut_only_when_registered() {
        let body = notification_body(DEFAULT_BINDING, true);
        assert_eq!(
            body,
            "Saia da sessão e entre novamente para ver o ícone na barra superior. \
             O atalho Super+Alt+N já funciona."
        );
        assert!(!notification_body(DEFAULT_BINDING, false).contains("atalho"));
    }
}
