use std::process::ExitCode;

use ovpn_tray::app;
use ovpn_tray::instance::{self, Instance};

const HELP: &str = "OVPN Tray: OpenVPN için sistem tepsisi arayüzü

Kullanım: ovpn-tray [--hidden]

  --hidden    Pencere açmadan, yalnızca tepside başla
  --version   Sürümü yaz";

fn main() -> ExitCode {
    let mut hidden = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--hidden" => hidden = true,
            "--version" => {
                println!("ovpn-tray {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("ovpn-tray: bilinmeyen seçenek: {other}\n\n{HELP}");
                return ExitCode::from(2);
            }
        }
    }
    let listener = match instance::acquire() {
        Ok(Instance::First(listener)) => listener,
        Ok(Instance::AlreadyRunning) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ovpn-tray: başlatılamadı: {e}");
            return ExitCode::FAILURE;
        }
    };
    match app::run(listener, hidden) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ovpn-tray: arayüz açılamadı: {e}");
            ExitCode::FAILURE
        }
    }
}
