//! Janela de teste só com o editor de descrição (texto + imagens).
//!
//! `cargo run --example editor_demo -- <pasta das imagens> [descrição inicial]`
//!
//! Imprime em stdout cada evento do editor (`CHANGED <descrição em JSON>`,
//! `EXTERNAL true|false`, `ERROR <mensagem>`). Não usa os dados do app.

#[allow(dead_code)]
#[path = "../src/desc_editor.rs"]
mod desc_editor;
#[allow(dead_code)]
#[path = "../src/images.rs"]
mod images;
#[allow(dead_code)]
#[path = "../src/model.rs"]
mod model;

use std::io::Write;
use std::path::PathBuf;

use adw::prelude::*;

fn emit(line: String) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn main() -> gtk::glib::ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next().map(PathBuf::from) else {
        eprintln!("uso: editor_demo <pasta das imagens> [descrição inicial]");
        return gtk::glib::ExitCode::FAILURE;
    };
    let initial = args.next().unwrap_or_default();

    let app = adw::Application::builder()
        .application_id("io.github.ronaldosnb.NotesUbuntu.EditorDemo")
        .flags(gtk::gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(move |app| {
        let editor = desc_editor::DescriptionEditor::new(dir.clone());
        editor.set_description(&initial);
        let e = editor.clone();
        editor.connect_changed(move || {
            emit(format!("CHANGED {}", serde_json::to_string(&e.description()).unwrap()));
        });
        editor.connect_external_dialog(|open| emit(format!("EXTERNAL {open}")));
        editor.connect_error(|msg| emit(format!("ERROR {msg}")));
        emit(format!("LOADED {}", serde_json::to_string(&editor.description()).unwrap()));

        let scrolled = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&editor.widget())
            .vexpand(true)
            .build();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Editor de descrição")
            .default_width(520)
            .default_height(640)
            .content(&scrolled)
            .build();
        window.present();
        editor.grab_focus();
    });
    app.run_with_args::<&str>(&[])
}
