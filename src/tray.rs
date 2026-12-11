//! Ícone na barra superior (StatusNotifierItem via ksni).
//!
//! Usa a API `ksni::blocking` com o backend `async-io` (sem runtime tokio): o
//! serviço D-Bus roda em threads próprias do ksni, então pode ser iniciado a
//! partir da thread principal do GTK sem bloquear o main loop. Os eventos são
//! enviados por um `async_channel::Sender`, que o lado GTK consome com
//! `glib::spawn_future_local`.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use ksni::blocking::TrayMethods;
use ksni::menu::{MenuItem, StandardItem};
use ksni::{Category, Status, ToolTip};

const TRAY_ID: &str = "notes-ubuntu";
const TRAY_TITLE: &str = "Notes Ubuntu";
const ICON_NAME: &str = "notes-ubuntu-symbolic";
const FALLBACK_ICON_NAME: &str = "checkbox-checked-symbolic";
const ICON_REL_PATH: &str = "hicolor/symbolic/apps/notes-ubuntu-symbolic.svg";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayEvent {
    Toggle,
    Quit,
}

/// Mantém o ícone vivo. Clonar é barato; soltar todos os handles NÃO remove o
/// ícone (use [`TrayHandle::shutdown`]).
#[derive(Clone)]
pub struct TrayHandle {
    inner: ksni::blocking::Handle<NotesTray>,
}

impl TrayHandle {
    /// Atualiza a descrição do tooltip com o número de atividades pendentes.
    pub fn set_pending_count(&self, n: usize) {
        self.inner.update(|tray| tray.pending = n);
    }

    /// Remove o ícone da barra e espera o serviço terminar. Idempotente.
    pub fn shutdown(&self) {
        self.inner.shutdown().wait();
    }
}

/// Inicia o StatusNotifierItem em segundo plano.
///
/// Retorna `Err` apenas em falhas reais de D-Bus (por exemplo, sem barramento de
/// sessão). Se o `org.kde.StatusNotifierWatcher` ainda não existir (tela
/// bloqueada, ou login antes de a extensão appindicator carregar), o serviço
/// continua vivo e o ksni registra o item quando o watcher aparecer
/// (via `NameOwnerChanged`), inclusive a cada vez que ele reaparecer.
pub fn spawn(tx: async_channel::Sender<TrayEvent>) -> Result<TrayHandle, String> {
    let (icon_name, icon_theme_path) = resolve_icon();
    let tray = NotesTray {
        tx,
        pending: 0,
        icon_name,
        icon_theme_path,
    };
    tray.assume_sni_available(true)
        .spawn()
        .map(|inner| TrayHandle { inner })
        .map_err(|e| format!("não foi possível criar o ícone da barra: {e}"))
}

struct NotesTray {
    tx: async_channel::Sender<TrayEvent>,
    pending: usize,
    icon_name: String,
    icon_theme_path: String,
}

impl NotesTray {
    fn send(&self, event: TrayEvent) {
        // Nunca bloqueia a thread do D-Bus; se o receptor sumiu, ignora.
        let _ = self.tx.try_send(event);
    }
}

impl ksni::Tray for NotesTray {
    // Clique esquerdo chama `activate` em vez de abrir o menu.
    const MENU_ON_ACTIVATE: bool = false;

    fn id(&self) -> String {
        TRAY_ID.into()
    }

    fn title(&self) -> String {
        TRAY_TITLE.into()
    }

    fn category(&self) -> Category {
        Category::ApplicationStatus
    }

    fn status(&self) -> Status {
        Status::Active
    }

    fn icon_name(&self) -> String {
        self.icon_name.clone()
    }

    fn icon_theme_path(&self) -> String {
        self.icon_theme_path.clone()
    }

    fn tool_tip(&self) -> ToolTip {
        ToolTip {
            title: TRAY_TITLE.into(),
            description: pending_description(self.pending),
            ..Default::default()
        }
    }

    fn watcher_online(&self) {
        eprintln!("notes-ubuntu: StatusNotifierWatcher disponível; registrando ícone");
    }

    fn watcher_offline(&self, reason: ksni::OfflineReason) -> bool {
        match reason {
            ksni::OfflineReason::Error(e) => {
                eprintln!("notes-ubuntu: StatusNotifierWatcher indisponível ({e}); aguardando");
            }
            _ => eprintln!("notes-ubuntu: StatusNotifierWatcher saiu; aguardando ele voltar"),
        }
        // Mantém o serviço vivo: o ksni re-registra quando o watcher voltar.
        true
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.send(TrayEvent::Toggle);
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem {
                label: "Abrir/fechar atividades".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayEvent::Toggle)),
                ..Default::default()
            }
            .into(),
            MenuItem::Separator,
            StandardItem {
                label: "Sair".into(),
                icon_name: "application-exit-symbolic".into(),
                activate: Box::new(|t: &mut Self| t.send(TrayEvent::Quit)),
                ..Default::default()
            }
            .into(),
        ]
    }
}

fn pending_description(n: usize) -> String {
    match n {
        0 => "Nenhuma atividade pendente".into(),
        1 => "1 atividade pendente".into(),
        n => format!("{n} atividades pendentes"),
    }
}

/// Decide `(icon_name, icon_theme_path)`.
///
/// 1. `<CARGO_MANIFEST_DIR>/assets/icons` com o SVG → usa como theme path
///    (execução a partir do repositório, `cargo run`).
/// 2. SVG instalado no tema hicolor do usuário ou do sistema → theme path vazio.
/// 3. Nenhum dos dois → ícone padrão do tema (`checkbox-checked-symbolic`).
fn resolve_icon() -> (String, String) {
    let repo_icons = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
    if repo_icons.join(ICON_REL_PATH).is_file() {
        return (ICON_NAME.into(), repo_icons.to_string_lossy().into_owned());
    }
    if installed_icon_dirs()
        .iter()
        .any(|dir| dir.join(ICON_REL_PATH).is_file())
    {
        return (ICON_NAME.into(), String::new());
    }
    (FALLBACK_ICON_NAME.into(), String::new())
}

/// Diretórios `icons/` do XDG (usuário primeiro, depois sistema).
fn installed_icon_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    match std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        Some(home) => dirs.push(PathBuf::from(home).join("icons")),
        None => {
            if let Some(home) = std::env::var_os("HOME") {
                dirs.push(PathBuf::from(home).join(".local/share/icons"));
            }
        }
    }
    let data_dirs = std::env::var("XDG_DATA_DIRS")
        .ok()
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    dirs.extend(
        data_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| PathBuf::from(d).join("icons")),
    );
    dirs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pending_text() {
        assert_eq!(pending_description(0), "Nenhuma atividade pendente");
        assert_eq!(pending_description(1), "1 atividade pendente");
        assert_eq!(pending_description(5), "5 atividades pendentes");
    }
}
