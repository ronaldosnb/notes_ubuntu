//! notes-ubuntu: checklist de atividades que vive na barra superior do GNOME.
//!
//! Contrato de linha de comando (instância única via GApplication,
//! app id `io.github.ronaldosnb.NotesUbuntu`):
//! - `notes-ubuntu`              inicia (se preciso) e alterna a janela
//! - `notes-ubuntu --toggle`     alterna a janela (usado pelo atalho global)
//! - `notes-ubuntu --background` inicia sem mostrar a janela (início automático)
//! - `notes-ubuntu --quit`       encerra a instância em execução

mod model;
mod storage;
mod tray;
mod window;

pub const APP_ID: &str = "io.github.ronaldosnb.NotesUbuntu";

fn main() {
    // Implementado na segunda rodada (integração).
}
