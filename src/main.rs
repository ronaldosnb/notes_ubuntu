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
//!
//! Variáveis de ambiente usadas em testes (caminho completo de um arquivo JSON):
//! - `NOTES_UBUNTU_DATA`   substitui o arquivo de dados padrão;
//! - `NOTES_UBUNTU_CONFIG` substitui o arquivo com o tamanho da janela.

mod expand;
mod focus_guard;
mod images;
mod model;
mod storage;
mod window;

use std::cell::RefCell;
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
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
  --help         mostra esta ajuda
";

#[derive(Debug, PartialEq, Eq)]
enum Command {
    Toggle,
    Background,
    Quit,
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

fn startup(app: &adw::Application) -> AppCtx {
    let path = path_from_env(DATA_ENV, storage::data_path);
    let state = Rc::new(RefCell::new(storage::load(&path)));
    let persist = move |list: &TaskList| -> Result<(), String> {
        storage::save(&path, list).map_err(|e| e.to_string())
    };
    let size_path = path_from_env(CONFIG_ENV, storage::window_size_path);
    let window = NotesWindow::new(app, state, Box::new(persist), size_path);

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
        assert_eq!(parse_args(&["--help"]), Ok(Command::Help));
        assert_eq!(parse_args(&["-h"]), Ok(Command::Help));
    }

    #[test]
    fn parse_rejects_unknown_and_extra_args() {
        assert!(parse_args(&["--foo"]).is_err());
        assert!(parse_args(&["toggle"]).is_err());
        assert!(parse_args(&["--toggle", "--quit"]).is_err());
    }
}
