//! Profili kullanıcının varsayılan metin düzenleyicisinde açar.
//!
//! `xdg-open` kullanılmaz: `.ovpn` dosyaları çoğu masaüstünde düzenleyiciyle
//! değil, sistemin VPN içe aktarma penceresiyle eşleşir.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::i18n::{Text, text};
use crate::paths;

/// Düzenleyiciyi başlatır, kapanmasını beklemez.
pub fn open(file: &Path) -> Result<(), Text> {
    let editor = default_editor().ok_or_else(|| {
        text!(
            "Varsayılan metin düzenleyicisi bulunamadı. Sistem ayarlarından bir tane seç.",
            "No default text editor found. Choose one in your system settings.",
        )
    })?;
    // Çıktı yakalanmaz: düzenleyici aynı boruyu devralır ve kapanana kadar bekletirdi
    let status = Command::new("gio")
        .arg("launch")
        .args([&editor, file])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(s) => Err(text!("Metin düzenleyicisi açılamadı: {s}", "Could not open the text editor: {s}")),
        Err(e) => Err(text!("Metin düzenleyicisi açılamadı: gio: {e}", "Could not open the text editor: gio: {e}")),
    }
}

/// Düz metin dosyalarını açan uygulamanın `.desktop` dosyası
fn default_editor() -> Option<PathBuf> {
    let out = Command::new("xdg-mime").args(["query", "default", "text/plain"]).output().ok()?;
    find_desktop(String::from_utf8_lossy(&out.stdout).trim(), &paths::application_dirs())
}

fn find_desktop(id: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    if id.is_empty() {
        return None;
    }
    dirs.iter().map(|d| d.join(id)).find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn the_first_directory_wins() {
        let tmp = std::env::temp_dir().join(format!("ovpn-tray-editor-{}", std::process::id()));
        let dirs = [tmp.join("user"), tmp.join("system")];
        for d in &dirs {
            fs::create_dir_all(d).unwrap();
            fs::write(d.join("a.desktop"), "").unwrap();
        }
        fs::write(dirs[1].join("b.desktop"), "").unwrap();
        assert_eq!(find_desktop("a.desktop", &dirs), Some(dirs[0].join("a.desktop")));
        assert_eq!(find_desktop("b.desktop", &dirs), Some(dirs[1].join("b.desktop")));
        assert_eq!(find_desktop("yok.desktop", &dirs), None);
        assert_eq!(find_desktop("", &dirs), None);
        fs::remove_dir_all(&tmp).unwrap();
    }
}
