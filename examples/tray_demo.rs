//! Demo descartável do ícone da barra: `cargo run --example tray_demo`.
//! Imprime os eventos recebidos e sai após ~60 s ou ao escolher "Sair".

#[path = "../src/tray.rs"]
mod tray;

use std::time::Duration;

fn main() {
    let (tx, rx) = async_channel::unbounded();
    let handle = match tray::spawn(tx) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    handle.set_pending_count(3);
    println!("tray iniciado (pid {})", std::process::id());

    let deadline = std::time::Instant::now() + Duration::from_secs(60);
    while std::time::Instant::now() < deadline {
        match rx.try_recv() {
            Ok(ev) => {
                println!("{ev:?}");
                if ev == tray::TrayEvent::Quit {
                    break;
                }
            }
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
    handle.shutdown();
    println!("encerrado");
}
