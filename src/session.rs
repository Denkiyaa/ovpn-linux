//! openvpn sürecini root olarak başlatır ve yönetim soketi üzerinden konuşur.
//!
//! Süreç arka plana (daemon) alınır: arayüz çökse bile tünel ayakta kalır ve
//! uygulama yeniden açılınca [`Session::attach`] ile kaldığı yerden devam eder.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::i18n::{Lang, Text, text};
use crate::link::explain;
use crate::mgmt::{self, Msg, quote};
use crate::paths;
use crate::profile::{Profile, sanitize};

#[derive(Debug)]
pub enum Event {
    Msg(Msg),
    /// Süreç hiç başlayamadı
    LaunchFailed(Text),
    /// Süreç kapandı
    Ended,
}

#[derive(Default)]
struct Shared {
    writer: Option<UnixStream>,
    stop: bool,
}

pub struct Session {
    shared: Arc<Mutex<Shared>>,
}

struct Files {
    dir: PathBuf,
    socket: PathBuf,
    config: PathBuf,
    /// Hangi profilin çalıştığı; yeniden bağlanırken okunur
    active: PathBuf,
}

impl Files {
    fn new() -> Self {
        let dir = paths::runtime_dir();
        Files {
            socket: dir.join("openvpn.sock"),
            config: dir.join("active.ovpn"),
            active: dir.join("active-profile"),
            dir,
        }
    }

    fn clean(&self) {
        for f in [&self.socket, &self.config, &self.active] {
            let _ = fs::remove_file(f);
        }
    }
}

impl Session {
    /// Yeni bir openvpn süreci başlatır.
    pub fn start(profile: &Profile, sink: impl Fn(Event) + Send + 'static) -> Self {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let (state, profile) = (shared.clone(), profile.clone());
        thread::spawn(move || {
            let files = Files::new();
            let result = launch(&profile, &files).and_then(|()| {
                connect(&files.socket, Duration::from_secs(5))
                    .ok_or_else(|| {
                    text!(
                        "OpenVPN başladı ama yönetim soketi açılmadı.",
                        "OpenVPN started, but its management socket did not open.",
                    )
                })
            });
            match result {
                Ok(stream) => converse(stream, &state, &sink),
                Err(why) => {
                    files.clean();
                    return sink(Event::LaunchFailed(why));
                }
            }
            files.clean();
            sink(Event::Ended);
        });
        Session { shared }
    }

    /// Önceki çalışmadan ayakta kalmış bir tünel varsa ona bağlanır.
    pub fn attach(sink: impl Fn(Event) + Send + 'static) -> Option<(Self, PathBuf)> {
        let files = Files::new();
        let Some(stream) = connect(&files.socket, Duration::ZERO) else {
            files.clean();
            return None;
        };
        let active = PathBuf::from(fs::read_to_string(&files.active).ok()?);
        let shared = Arc::new(Mutex::new(Shared::default()));
        let state = shared.clone();
        thread::spawn(move || {
            converse(stream, &state, &sink);
            files.clean();
            sink(Event::Ended);
        });
        Some((Session { shared }, active))
    }

    /// Tüneli düzgünce kapattırır. Süreç henüz başlıyorsa, başlar başlamaz kapanır.
    pub fn stop(&self) {
        let mut s = self.shared.lock().unwrap();
        s.stop = true;
        if let Some(w) = &mut s.writer {
            let _ = w.write_all(b"signal SIGTERM\n");
        }
    }

    pub fn answer(&self, realm: &str, username: Option<&str>, password: &str) {
        let realm = quote(realm);
        let mut cmd = String::new();
        if let Some(user) = username {
            cmd = format!("username {realm} {}\n", quote(user));
        }
        cmd += &format!("password {realm} {}\n", quote(password));
        if let Some(w) = &mut self.shared.lock().unwrap().writer {
            let _ = w.write_all(cmd.as_bytes());
        }
    }
}

fn connect(socket: &Path, patience: Duration) -> Option<UnixStream> {
    let deadline = Instant::now() + patience;
    loop {
        match UnixStream::connect(socket) {
            Ok(s) => return Some(s),
            Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(40)),
            Err(_) => return None,
        }
    }
}

/// Süreç bitene kadar mesajları iletir.
fn converse(stream: UnixStream, shared: &Mutex<Shared>, sink: &impl Fn(Event)) {
    let Ok(mut writer) = stream.try_clone() else { return };
    // "hold off": sonraki yeniden denemelerde OpenVPN kendi bekleme süresini uygular
    let _ = writer.write_all(b"pid\nlog on all\nstate on all\nbytecount 1\nhold off\n");
    {
        let mut s = shared.lock().unwrap();
        if s.stop {
            let _ = writer.write_all(b"signal SIGTERM\n");
        }
        s.writer = writer.try_clone().ok();
    }
    let mut reader = BufReader::new(stream);
    let mut line = Vec::new();
    let mut own_pid = None;
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Some(msg) = mgmt::parse(&String::from_utf8_lossy(&line)) else { continue };
        if let Msg::Pid(pid) = msg {
            own_pid = Some(pid);
        }
        if msg == Msg::Hold && !shared.lock().unwrap().stop {
            let _ = writer.write_all(b"hold release\n");
        }
        sink(Event::Msg(msg));
    }
    shared.lock().unwrap().writer = None;
    // Soket, süreçten önce kapanır. Hemen yeniden bağlanılırsa eski tünel aygıtı
    // hâlâ duruyor olabilir ve kapanan süreç yabancı bir bağlantı sanılabilir.
    if let Some(pid) = own_pid {
        wait_gone(&[pid], Duration::from_secs(3));
    }
}

fn launch(profile: &Profile, files: &Files) -> Result<(), Text> {
    let openvpn = openvpn_path().ok_or_else(|| {
        text!(
            "OpenVPN kurulu değil. Kurmak için: sudo pacman -S openvpn",
            "OpenVPN is not installed. To install it: sudo pacman -S openvpn",
        )
    })?;
    let raw = fs::read(&profile.path).map_err(|e| text!("Profil okunamadı: {e}", "Could not read the profile: {e}"))?;
    let (config, removed) = sanitize(&String::from_utf8_lossy(&raw));

    paths::ensure_private_dir(&files.dir)
        .map_err(|e| text!("Geçici dizin açılamadı: {e}", "Could not open the temporary directory: {e}"))?;
    files.clean();
    let write = |path: &Path, body: &str| {
        fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?.write_all(body.as_bytes())
    };
    write(&files.config, &config)
        .and_then(|()| write(&files.active, &profile.path.to_string_lossy()))
        .map_err(|e| text!("Geçici profil yazılamadı: {e}", "Could not write the temporary profile: {e}"))?;
    if !removed.is_empty() {
        let what = Lang::load().pick("profilde yok sayılan ayarlar", "ignored profile settings");
        eprintln!("ovpn-tray: {what}: {}", removed.join(", "));
    }

    let out = elevated(&openvpn, &arguments(profile, files, &user_name()))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    Err(text
        .lines()
        .find_map(explain)
        .or_else(|| text.lines().rev().find(|l| !l.trim().is_empty()).map(Text::raw))
        .unwrap_or_else(|| text!("OpenVPN başlatılamadı.", "Could not start OpenVPN.")))
}

/// Komut satırındaki ayarlar `--config`'den sonra geldiği için profili ezer.
fn arguments(profile: &Profile, files: &Files, user: &str) -> Vec<String> {
    let path = |p: &Path| p.to_string_lossy().into_owned();
    let mut args: Vec<String> = vec![
        "--cd".into(),
        path(profile.path.parent().unwrap_or(Path::new("/"))),
        "--config".into(),
        path(&files.config),
        "--management".into(),
        path(&files.socket),
        "unix".into(),
        "--daemon".into(),
        "ovpn-tray".into(),
        "--script-security".into(),
        "1".into(),
        "--verb".into(),
        "3".into(),
        "--management-log-cache".into(),
        "500".into(),
        "--management-client-user".into(),
        user.into(),
        "--management-hold".into(),
        "--management-query-passwords".into(),
    ];
    if profile.asks_login {
        // Yanlış parolada kapanmak yerine yeniden sorulsun
        args.extend(["--auth-retry".into(), "interact".into()]);
    }
    args
}

/// Önce parolasız sudo'yu dener, izin yoksa sistemin parola penceresini açar.
fn elevated(program: &Path, args: &[String]) -> Result<Output, Text> {
    let sudo = Command::new("sudo").env("LC_ALL", "C").arg("-n").arg(program).args(args).output();
    if let Ok(out) = sudo {
        let refused = !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("sudo:");
        if !refused {
            return Ok(out);
        }
    }
    let out = Command::new("pkexec")
        .arg(program)
        .args(args)
        .output()
        .map_err(|_| {
            text!(
                "Yönetici izni alınamadı: sudo da pkexec de kullanılamıyor.",
                "Could not get administrator permission: neither sudo nor pkexec is available.",
            )
        })?;
    match out.status.code() {
        Some(126 | 127) => Err(text!("Yönetici izni verilmedi.", "Administrator permission was not granted.")),
        _ => Ok(out),
    }
}

fn openvpn_path() -> Option<PathBuf> {
    ["/usr/bin/openvpn", "/usr/sbin/openvpn", "/usr/local/sbin/openvpn"].map(PathBuf::from).into_iter().find(|p| p.exists())
}

fn user_name() -> String {
    // SAFETY: getpwuid'in döndürdüğü kayıt hemen kopyalanıyor
    unsafe {
        let pw = libc::getpwuid(libc::geteuid());
        if pw.is_null() {
            return std::env::var("USER").unwrap_or_default();
        }
        std::ffi::CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned()
    }
}

/// Bu uygulamanın başlatmadığı bir openvpn süreci.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Foreign {
    pub pid: u32,
    pub name: String,
}

/// Aynı rotaları iki tünel birden ekleyemez; bağlanmadan önce buna bakılır.
pub fn foreign_tunnels() -> Vec<Foreign> {
    let own = Files::new().config;
    let Ok(proc) = fs::read_dir("/proc") else { return Vec::new() };
    proc.flatten()
        .filter_map(|e| {
            let pid: u32 = e.file_name().to_str()?.parse().ok()?;
            is_openvpn(pid).then_some(())?;
            let raw = fs::read(e.path().join("cmdline")).ok()?;
            let args: Vec<_> = raw.split(|b| *b == 0).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
            let config = args.iter().position(|a| a == "--config").and_then(|i| args.get(i + 1));
            if config.is_some_and(|c| Path::new(c) == own) || is_server(&args, config.map(Path::new)) {
                return None;
            }
            let name = config
                .and_then(|c| Path::new(c).file_stem())
                .map_or_else(|| format!("openvpn (pid {pid})"), |s| s.to_string_lossy().into_owned());
            Some(Foreign { pid, name })
        })
        .collect()
}

/// Bu makinede çalışan bir OpenVPN sunucusu tünelimizle çakışmaz, ona dokunulmaz.
fn is_server(args: &[String], config: Option<&Path>) -> bool {
    args.iter().any(|a| matches!(a.as_str(), "--server" | "--server-bridge" | "--tls-server"))
        || config
            .and_then(|c| fs::read_to_string(c).ok())
            .is_some_and(|text| Profile::parse(Path::new(""), &text).remote.host.is_empty())
}

/// Bu pid hâlâ yaşayan bir openvpn mi? (Z: bitmiş, toplanmayı bekliyor)
fn is_openvpn(pid: u32) -> bool {
    fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.split_once(" (openvpn) ").is_some_and(|(_, rest)| !rest.starts_with('Z')))
}

fn wait_gone(pids: &[u32], patience: Duration) -> bool {
    let deadline = Instant::now() + patience;
    while pids.iter().any(|p| is_openvpn(*p)) {
        if Instant::now() > deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(20));
    }
    true
}

/// Verilen süreçleri kapatır ve gerçekten kapanmalarını bekler.
pub fn close_foreign(tunnels: &[Foreign]) -> Result<(), Text> {
    // Onay penceresi açıkken pid başka bir sürece geçmiş olabilir
    let pids: Vec<u32> = tunnels.iter().map(|t| t.pid).filter(|p| is_openvpn(*p)).collect();
    if pids.is_empty() {
        return Ok(());
    }
    elevated(Path::new("/usr/bin/kill"), &pids.iter().map(u32::to_string).collect::<Vec<_>>())?;
    if wait_gone(&pids, Duration::from_secs(8)) {
        Ok(())
    } else {
        Err(text!("Diğer OpenVPN bağlantısı kapanmadı.", "The other OpenVPN connection did not close."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_arguments_come_after_the_profile() {
        let files = Files::new();
        let mut profile = Profile::parse(Path::new("/p/ev.ovpn"), "remote a\n");
        let args = arguments(&profile, &files, "ali");
        let at = |name: &str| args.iter().position(|a| a == name);
        assert!(at("--config") < at("--script-security") && at("--config") < at("--management"));
        assert_eq!(args[at("--cd").unwrap() + 1], "/p");
        assert_eq!(at("--auth-retry"), None);
        profile.asks_login = true;
        assert!(arguments(&profile, &files, "ali").contains(&"--auth-retry".to_owned()));
    }

    #[test]
    fn servers_are_never_mistaken_for_clients() {
        let args = |s: &str| s.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert!(is_server(&args("openvpn --port 1194 --server 10.8.0.0 255.255.255.0"), None));
        assert!(!is_server(&args("openvpn --config /etc/openvpn/yok.conf"), Some(Path::new("/etc/openvpn/yok.conf"))));
    }
}
