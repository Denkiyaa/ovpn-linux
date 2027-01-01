use std::process::ExitCode;

use ovpn_tray::app;
use ovpn_tray::i18n::Lang;
use ovpn_tray::instance::{self, Instance};

const HELP_TR: &str = "OVPN Tray: OpenVPN için sistem tepsisi arayüzü

Kullanım: ovpn-tray [--hidden]

  --hidden    Pencere açmadan, yalnızca tepside başla
  --version   Sürümü yaz";

const HELP_EN: &str = "OVPN Tray: a system tray interface for OpenVPN

Usage: ovpn-tray [--hidden]

  --hidden    Start in the tray without opening a window
  --version   Print the version";

fn main() -> ExitCode {
    let lang = Lang::load();
    let help = lang.pick(HELP_TR, HELP_EN);
    let mut hidden = false;
    for arg in std::env::args().skip(1) {
        match arg.as_str() {
            "--hidden" => hidden = true,
            "--version" => {
                println!("ovpn-tray {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{help}");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("ovpn-tray: {}: {other}\n\n{help}", lang.pick("bilinmeyen seçenek", "unknown option"));
                return ExitCode::from(2);
            }
        }
    }
    let listener = match instance::acquire() {
        Ok(Instance::First(listener)) => listener,
        Ok(Instance::AlreadyRunning) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ovpn-tray: {}: {e}", lang.pick("başlatılamadı", "could not start"));
            return ExitCode::FAILURE;
        }
    };
    match app::run(listener, hidden, lang) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ovpn-tray: {}: {e}", lang.pick("arayüz açılamadı", "could not open the interface"));
            ExitCode::FAILURE
        }
    }
}
