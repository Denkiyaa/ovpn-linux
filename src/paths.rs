//! Uygulamanın kullandığı dizinler.

use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var).map(PathBuf::from) {
        Some(p) if p.is_absolute() => p,
        _ => home().join(fallback),
    }
}

/// Profillerin durduğu dizin. Python sürümüyle aynı yer, bu yüzden eski
/// profiller taşınmadan görünür.
pub fn profiles_dir() -> PathBuf {
    xdg("XDG_DATA_HOME", ".local/share").join("openvpn-tray/profiles")
}

/// Son seçilen profilin yolunu tutan dosya.
pub fn last_profile_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("ovpn-tray/last-profile")
}

/// Varsa pencere geniş görünümde açılır, yoksa dikey.
pub fn wide_view_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("ovpn-tray/wide-view")
}

/// Varsa uygulama açılınca seçili profile kendiliğinden bağlanır.
pub fn auto_connect_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("ovpn-tray/auto-connect")
}

/// Seçilen arayüz dilini tutan dosya ("tr" ya da "en").
pub fn language_file() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("ovpn-tray/language")
}

/// `.desktop` dosyalarının arandığı dizinler, öncelik sırasıyla.
pub fn application_dirs() -> Vec<PathBuf> {
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(xdg("XDG_DATA_HOME", ".local/share"))
        .chain(std::env::split_paths(&system))
        .map(|d| d.join("applications"))
        .collect()
}

/// Soketlerin ve çalışan bağlantı kaydının durduğu, yalnızca kullanıcıya açık
/// geçici dizin.
pub fn runtime_dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(p) if p.is_absolute() => p.join("ovpn-tray"),
        _ => xdg("XDG_CACHE_HOME", ".cache").join("ovpn-tray/run"),
    }
}

/// Dizini 0700 izniyle oluşturur, varsa iznini düzeltir.
pub fn ensure_private_dir(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
}
