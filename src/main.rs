//! notes-ubuntu: checklist de atividades aberto pela barra superior do GNOME.
//!
//! O ícone da barra é uma extensão do GNOME Shell que só executa
//! `notes-ubuntu` (alternar) ao ser clicada.
//!
//! Contrato de linha de comando (instância única via GApplication,
//! app id `io.github.ronaldosnb.NotesUbuntu`):
//! - `notes-ubuntu`              inicia (se preciso) e alterna a janela
//! - `notes-ubuntu --toggle`     alterna a janela (usado pelo atalho global)
//! - `notes-ubuntu --background` inicia sem mostrar a janela (início automático)
//! - `notes-ubuntu --quit`       encerra a instância em execução
//! - `notes-ubuntu --setup`      ativa a extensão e registra o atalho (sem GUI)
//! - `notes-ubuntu --cleanup`    desfaz o `--setup` (sem GUI; mantém os dados)
//!
//! Na primeira execução da instância primária, a configuração do GNOME é
//! feita automaticamente (ver [`setup`]).
//!
//! Variáveis de ambiente usadas em testes (caminho completo de um arquivo JSON):
//! - `NOTES_UBUNTU_DATA`   substitui o arquivo de dados padrão;
//! - `NOTES_UBUNTU_CONFIG` substitui o arquivo com o tamanho da janela;
//! - `NOTES_UBUNTU_SETUP`  substitui o marcador da configuração inicial.
//!
//! `NOTES_UBUNTU_SHORTCUT` escolhe o atalho registrado (padrão `<Super><Alt>n`).

mod desc_editor;
mod detail;
mod expand;
mod focus_guard;
mod images;
mod model;
mod setup;
mod storage;
mod window;

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use adw::prelude::*;
use gtk::{gio, glib};

use crate::model::TaskList;
use crate::window::NotesWindow;

pub const APP_ID: &str = "io.github.ronaldosnb.NotesUbuntu";

const DATA_ENV: &str = "NOTES_UBUNTU_DATA";
const CONFIG_ENV: &str = "NOTES_UBUNTU_CONFIG";

const USAGE: &str = "\
Uso: notes-ubuntu [OPÇÃO]

  (sem opção)    inicia o app (se preciso) e mostra/oculta a janela
  --toggle       mostra/oculta a janela
  --background   inicia sem mostrar a janela
  --quit         encerra o app
  --setup        ativa a extensão do GNOME Shell e registra o atalho
                 Super+Alt+N (ou NOTES_UBUNTU_SHORTCUT) para este usuário
  --cleanup      remove o atalho e desativa a extensão (mantém as tarefas)
  --help         mostra esta ajuda

Na primeira vez que o app é aberto, o --setup é feito automaticamente.
";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Toggle,
    Background,
    Quit,
    Setup,
    Cleanup,
    Help,
}

/// Interpreta os argumentos (sem o nome do programa).
fn parse_args<S: AsRef<OsStr>>(args: &[S]) -> Result<Command, String> {
    match args {
        [] => Ok(Command::Toggle),
        [arg] => match arg.as_ref().to_str() {
            Some("--toggle") => Ok(Command::Toggle),
            Some("--background") => Ok(Command::Background),
            Some("--quit") => Ok(Command::Quit),
            Some("--setup") => Ok(Command::Setup),
            Some("--cleanup") => Ok(Command::Cleanup),
            Some("--help" | "-h") => Ok(Command::Help),
            _ => Err(format!(
                "notes-ubuntu: opção desconhecida: {}",
                arg.as_ref().to_string_lossy()
            )),
        },
        _ => Err("notes-ubuntu: use no máximo uma opção".to_owned()),
    }
}

/// Caminho da variável de ambiente `env`, se definida e não vazia; senão `default()`.
fn path_from_env(env: &str, default: fn() -> PathBuf) -> PathBuf {
    match std::env::var_os(env) {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => default(),
    }
}

/// Estado da instância primária, criado no `startup`.
struct AppCtx {
    window: NotesWindow,
    _hold: gio::ApplicationHoldGuard,
}

type SharedCtx = Rc<RefCell<Option<Rc<AppCtx>>>>;

fn ctx_of(shared: &SharedCtx) -> Option<Rc<AppCtx>> {
    shared.borrow().clone()
}

/// Apaga as imagens que nenhuma atividade usa, mas só se `list` veio mesmo
/// do arquivo: se ele estava corrompido, `storage::load` o renomeou e devolveu
/// uma lista vazia — limpar nesse caso apagaria todas as imagens. Devolve
/// quantas apagou (`None` = não limpou).
fn collect_unused_images(data_path: &Path, images_dir: &Path, list: &TaskList) -> Option<usize> {
    if !data_path.exists() || list.is_empty() {
        return None;
    }
    match images::collect_garbage(images_dir, list) {
        Ok(removed) => Some(removed),
        Err(e) => {
            eprintln!(
                "notes-ubuntu: não foi possível limpar as imagens em {}: {e}",
                images_dir.display()
            );
            None
        }
    }
}

fn startup(app: &adw::Application) -> AppCtx {
    let path = path_from_env(DATA_ENV, storage::data_path);
    let list = storage::load(&path);
    let images_dir = images::images_dir(&path);
    if let Some(removed @ 1..) = collect_unused_images(&path, &images_dir, &list) {
        eprintln!(
            "notes-ubuntu: {removed} imagem(ns) sem uso apagada(s) de {}",
            images_dir.display()
        );
    }
    let state = Rc::new(RefCell::new(list));
    let persist = move |list: &TaskList| -> Result<(), String> {
        storage::save(&path, list).map_err(|e| e.to_string())
    };
    let size_path = path_from_env(CONFIG_ENV, storage::window_size_path);
    let window = NotesWindow::new(app, state, Box::new(persist), size_path, images_dir);

    // Ativa a extensão e registra o atalho só na primeira execução.
    setup::first_run(app);

    AppCtx {
        window,
        // Mantém a instância primária viva com a janela oculta.
        _hold: app.hold(),
    }
}

/// `true` se a instância primária já está no barramento de sessão (na dúvida, `true`).
fn primary_running() -> bool {
    let Ok(conn) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return true;
    };
    conn.call_sync(
        Some("org.freedesktop.DBus"),
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        Some(&(APP_ID,).to_variant()),
        Some(glib::VariantTy::new("(b)").expect("tipo válido")),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    )
    .ok()
    .and_then(|reply| reply.get::<(bool,)>())
    .is_none_or(|(owned,)| owned)
}

fn main() -> glib::ExitCode {
    // Valida antes de falar com o D-Bus: opção inválida ou `--help` não devem
    // iniciar (e deixar rodando) uma instância primária.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match parse_args(&args) {
        Err(msg) => {
            eprint!("{msg}\n\n{USAGE}");
            return glib::ExitCode::from(2);
        }
        Ok(Command::Help) => {
            print!("{USAGE}");
            return glib::ExitCode::SUCCESS;
        }
        // Configuração do GNOME: não precisa da interface nem do D-Bus do app.
        Ok(Command::Setup) => return setup::cli_setup(),
        Ok(Command::Cleanup) => {
            let data = path_from_env(DATA_ENV, storage::data_path);
            let kept = [
                ("tarefas", data.clone()),
                ("imagens", images::images_dir(&data)),
                ("tamanho da janela", path_from_env(CONFIG_ENV, storage::window_size_path)),
            ];
            return setup::cli_cleanup(&kept);
        }
        // Nada para encerrar: não inicia uma instância só para fechá-la.
        Ok(Command::Quit) if !primary_running() => return glib::ExitCode::SUCCESS,
        Ok(_) => {}
    }

    let app = adw::Application::builder()
        .application_id(APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let shared: SharedCtx = Rc::default();

    app.connect_startup(glib::clone!(
        #[strong]
        shared,
        move |app| {
            let ctx = startup(app);
            shared.replace(Some(Rc::new(ctx)));
        }
    ));

    app.connect_command_line(glib::clone!(
        #[strong]
        shared,
        move |app, cmdline| {
            let args = cmdline.arguments();
            let args: &[OsString] = args.get(1..).unwrap_or_default();
            let command = match parse_args(args) {
                Ok(command) => command,
                Err(msg) => {
                    cmdline.printerr_literal(&format!("{msg}\n\n{USAGE}"));
                    return glib::ExitCode::from(2);
                }
            };
            let Some(ctx) = ctx_of(&shared) else {
                return glib::ExitCode::FAILURE;
            };
            match command {
                Command::Toggle => ctx.window.toggle(),
                Command::Background => {}
                Command::Quit => app.quit(),
                Command::Help => cmdline.print_literal(USAGE),
                // Tratados em `main` sem repassar à instância primária.
                Command::Setup | Command::Cleanup => {}
            }
            glib::ExitCode::SUCCESS
        }
    ));

    // Ativação via D-Bus (ex.: lançador DBusActivatable): só mostra.
    app.connect_activate(glib::clone!(
        #[strong]
        shared,
        move |_| {
            if let Some(ctx) = ctx_of(&shared) {
                ctx.window.show();
            }
        }
    ));

    app.connect_shutdown(glib::clone!(
        #[strong]
        shared,
        move |_| {
            if let Some(ctx) = shared.take() {
                ctx.window.shutdown();
            }
        }
    ));

    app.run()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_known_args() {
        let none: [&str; 0] = [];
        assert_eq!(parse_args(&none), Ok(Command::Toggle));
        assert_eq!(parse_args(&["--toggle"]), Ok(Command::Toggle));
        assert_eq!(parse_args(&["--background"]), Ok(Command::Background));
        assert_eq!(parse_args(&["--quit"]), Ok(Command::Quit));
        assert_eq!(parse_args(&["--setup"]), Ok(Command::Setup));
        assert_eq!(parse_args(&["--cleanup"]), Ok(Command::Cleanup));
        assert_eq!(parse_args(&["--help"]), Ok(Command::Help));
        assert_eq!(parse_args(&["-h"]), Ok(Command::Help));
    }

    /// Diretório temporário exclusivo, apagado no `drop`.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "notes-ubuntu-main-test-{}-{nanos}-{name}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Arquivo de dados + uma imagem sem uso em `images/`.
    fn setup_images(tmp: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
        let data = tmp.0.join("tasks.json");
        let dir = images::images_dir(&data);
        std::fs::create_dir_all(&dir).unwrap();
        let orphan = dir.join("0123456789abcdef-10.png");
        std::fs::write(&orphan, b"x").unwrap();
        (data, dir, orphan)
    }

    #[test]
    fn gc_skipped_when_data_file_was_corrupt() {
        let tmp = TempDir::new("corrupt");
        let (data, dir, orphan) = setup_images(&tmp);
        std::fs::write(&data, b"{ isto nao e json").unwrap();
        let list = storage::load(&data);
        assert!(list.is_empty());
        assert_eq!(collect_unused_images(&data, &dir, &list), None);
        assert!(orphan.exists(), "imagem apagada com o arquivo corrompido");
    }

    #[test]
    fn gc_skipped_without_data_file_or_with_empty_list() {
        let tmp = TempDir::new("missing");
        let (data, dir, orphan) = setup_images(&tmp);
        let list = storage::load(&data);
        assert_eq!(collect_unused_images(&data, &dir, &list), None);
        storage::save(&data, &TaskList::default()).unwrap();
        let list = storage::load(&data);
        assert_eq!(collect_unused_images(&data, &dir, &list), None);
        assert!(orphan.exists());
    }

    #[test]
    fn gc_runs_on_a_good_non_empty_list() {
        let tmp = TempDir::new("good");
        let (data, dir, orphan) = setup_images(&tmp);
        let mut list = TaskList::default();
        list.add("tarefa");
        storage::save(&data, &list).unwrap();
        let list = storage::load(&data);
        assert_eq!(collect_unused_images(&data, &dir, &list), Some(1));
        assert!(!orphan.exists());
    }

    #[test]
    fn parse_rejects_unknown_and_extra_args() {
        assert!(parse_args(&["--foo"]).is_err());
        assert!(parse_args(&["toggle"]).is_err());
        assert!(parse_args(&["--toggle", "--quit"]).is_err());
    }
}
