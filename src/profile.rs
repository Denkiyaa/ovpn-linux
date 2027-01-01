//! `.ovpn` profilleri: okuma, içe aktarma ve root olarak çalıştırmadan önce
//! tehlikeli satırları ayıklama.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::i18n::{Lang, Text, text};

/// openvpn root olarak çalıştığı için, profildeki bu satırlar başkasından gelen
/// bir `.ovpn` dosyasına root yetkisiyle komut çalıştırma ya da dosya yazma
/// imkânı verir. DNS'i zaten OpenVPN'in kendi `dns-updown` aracı ayarlıyor.
const STRIPPED: &[&str] = &[
    // komut çalıştıranlar
    "up", "down", "route-up", "route-pre-down", "ipchange", "tls-verify", "tls-crypt-v2-verify",
    "auth-user-pass-verify", "client-connect", "client-disconnect", "client-crresponse",
    "learn-address", "dns-updown", "iproute", "script-security",
    // paylaşılan kütüphane yükleyenler
    "plugin", "engine", "providers", "pkcs11-providers",
    // dosya yazanlar
    "log", "log-append", "status", "writepid", "replay-persist", "tls-export-cert",
    "ifconfig-pool-persist", "genkey", "mktun", "rmtun",
    // uygulamanın kendi yönettiği ayarlar
    "daemon", "cd", "chroot", "tmp-dir", "config",
];

/// İçe aktarırken dosya yolu yerine içeriği profile gömülenler.
const INLINABLE: &[&str] =
    &["ca", "cert", "key", "extra-certs", "tls-auth", "tls-crypt", "tls-crypt-v2", "crl-verify"];
/// Gömülemeyen ama yan dosya isteyenler; yolları mutlak yapılır.
const FILE_REFS: &[&str] = &["pkcs12", "auth-user-pass", "askpass"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Remote {
    pub host: String,
    pub port: String,
    pub proto: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub path: PathBuf,
    pub name: String,
    pub remote: Remote,
    /// Profilde yazan `route` satırı sayısı
    pub routes: usize,
    pub redirect_gateway: bool,
    /// Sunucunun gönderdiği rotalar yok sayılıyor
    pub nopull: bool,
    /// `pull-filter ignore` ile yok sayılan ön ekler
    pub ignored_pushes: Vec<String>,
    /// Kullanıcı adı ve parola sorulacak
    pub asks_login: bool,
}

/// Bir satırı OpenVPN'in kendi kurallarıyla parçalar: boşlukla ayrılır,
/// tırnak ve ters bölü desteklenir, `#` ve `;` yorum başlatır.
fn tokens(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some('\'') if c != '\'' => cur.push(c),
            Some(q) if c == q => quote = None,
            _ if c == '\\' => cur.extend(chars.next()),
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => {
                if in_token {
                    out.push(std::mem::take(&mut cur));
                    in_token = false;
                }
                continue;
            }
            None if !in_token && (c == '#' || c == ';') => break,
            None => cur.push(c),
        }
        in_token = true;
    }
    if in_token {
        out.push(cur);
    }
    if let Some(first) = out.first_mut()
        && first.len() >= 3
        && let Some(bare) = first.strip_prefix("--")
    {
        *first = bare.to_owned();
    }
    out
}

/// `<ca>` gibi bir blok başlatıyorsa etiket adını verir. OpenVPN yalnızca tek
/// parçalı satırları blok sayar; burada daha gevşek davranmak, blok sanılıp
/// atlanan satırların root'a ayar olarak gitmesi demek olurdu.
fn block_tag(tok: &[String]) -> Option<&str> {
    let [only] = tok else { return None };
    only.strip_prefix('<')?.strip_suffix('>').filter(|t| !t.is_empty() && !t.starts_with('/'))
}

enum Line {
    Directive(Vec<String>),
    /// `<etiket>` satırının kendisi
    BlockStart(String),
    /// Gömülü blokların içi ve kapanışı
    Opaque,
}

/// Satırları OpenVPN'in gördüğü gibi gezer. `<connection>` blokları gerçek ayar
/// içerdiği için içleri de ayar olarak gelir.
fn walk<'a>(text: &'a str, mut visit: impl FnMut(&'a str, Line)) {
    let mut closing: Option<String> = None;
    for line in text.trim_start_matches('\u{feff}').lines() {
        if let Some(end) = &closing {
            if line.trim_start().starts_with(end.as_str()) {
                closing = None;
            }
            visit(line, Line::Opaque);
            continue;
        }
        let mut tok = tokens(line);
        if let Some(tag) = block_tag(&tok).map(str::to_owned) {
            if tag != "connection" {
                closing = Some(format!("</{tag}>"));
            }
            visit(line, Line::BlockStart(tag));
            continue;
        }
        // "setenv opt up x", "up x" ile aynıdır; OpenVPN bunu blok kontrolünden sonra çözer
        while tok.len() > 2 && tok[0] == "setenv" && tok[1] == "opt" {
            tok.drain(..2);
        }
        visit(line, Line::Directive(tok));
    }
}

impl Profile {
    pub fn parse(path: &Path, text: &str) -> Self {
        let mut p = Profile {
            path: path.to_owned(),
            name: path.file_stem().unwrap_or_default().to_string_lossy().into_owned(),
            ..Default::default()
        };
        let (mut port, mut proto) = (String::from("1194"), String::from("udp"));
        let mut inline_login = false;
        walk(text, |_, tok| {
            let tok = match tok {
                Line::Directive(tok) => tok,
                Line::BlockStart(tag) => {
                    inline_login |= tag == "auth-user-pass";
                    return;
                }
                Line::Opaque => return,
            };
            let arg = |i: usize| tok.get(i).cloned().unwrap_or_default();
            match tok.first().map(String::as_str) {
                Some("remote") if p.remote.host.is_empty() => {
                    p.remote = Remote { host: arg(1), port: arg(2), proto: arg(3) }
                }
                Some("port" | "rport") => port = arg(1),
                Some("proto") => proto = arg(1),
                Some("route" | "route-ipv6") => p.routes += 1,
                Some("redirect-gateway" | "redirect-private") => p.redirect_gateway = true,
                Some("route-nopull") => p.nopull = true,
                Some("pull-filter") if arg(1) == "ignore" => p.ignored_pushes.push(arg(2)),
                Some("auth-user-pass") if tok.len() == 1 => p.asks_login = true,
                _ => {}
            }
        });
        p.asks_login &= !inline_login;
        if p.remote.port.is_empty() {
            p.remote.port = port;
        }
        if p.remote.proto.is_empty() {
            p.remote.proto = proto;
        }
        p.remote.proto = if p.remote.proto.starts_with("tcp") { "TCP" } else { "UDP" }.into();
        p
    }

    /// Yalnızca profildeki rotalar mı tünelden geçiyor?
    pub fn is_split(&self) -> bool {
        !self.redirect_gateway && self.ignores("redirect-gateway")
    }

    /// Sunucunun gönderdiği bu ayar yok sayılıyor mu?
    pub fn ignores(&self, pushed: &str) -> bool {
        let routing = ["route", "redirect-gateway", "redirect-private", "dhcp-option", "dns"];
        (self.nopull && routing.iter().any(|r| pushed.starts_with(r)))
            || self.ignored_pushes.iter().any(|f| pushed.starts_with(f.as_str()))
    }

    pub fn summary(&self, lang: Lang) -> String {
        match (self.is_split(), self.routes) {
            (true, 0) => lang.pick("Yalnızca VPN ağı", "VPN network only").into(),
            (true, 1) => lang.pick("Yalnızca 1 adres aralığı", "1 address range only").into(),
            (true, n) => lang.pick(format!("Yalnızca {n} adres aralığı"), format!("{n} address ranges only")),
            (false, _) => self.remote.host.clone(),
        }
    }
}

/// Root olarak çalışacak openvpn'e verilecek metin ve çıkarılan ayarların adları.
pub fn sanitize(text: &str) -> (String, Vec<String>) {
    let mut out = String::with_capacity(text.len());
    let mut removed = Vec::new();
    walk(text, |line, tok| {
        let name = match &tok {
            Line::Directive(tok) => tok.first(),
            _ => None,
        };
        match name {
            Some(d) if STRIPPED.contains(&d.as_str()) || d.starts_with("management") => {
                if !removed.contains(d) {
                    removed.push(d.clone());
                }
            }
            _ => out.push_str(line),
        }
        out.push('\n');
    });
    (out, removed)
}

/// Profilleri ada göre sıralı verir. Anahtar içerdikleri için izinlerini 0600 yapar.
pub fn list(dir: &Path) -> Vec<Profile> {
    let Ok(entries) = fs::read_dir(dir) else { return Vec::new() };
    let mut all: Vec<Profile> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("ovpn" | "conf")))
        .filter_map(|p| {
            let text = String::from_utf8_lossy(&fs::read(&p).ok()?).into_owned();
            let _ = fs::set_permissions(&p, fs::Permissions::from_mode(0o600));
            Some(Profile::parse(&p, &text))
        })
        .collect();
    all.sort_by_key(|p| p.name.to_lowercase());
    all
}

pub struct Imported {
    pub path: PathBuf,
    /// Çalıştırılırken yok sayılacak ayarlar
    pub ignored: Vec<String>,
}

/// Profili uygulamanın dizinine kopyalar. Yanındaki sertifika/anahtar dosyalarını
/// içine gömer, böylece asıl klasör silinse de profil çalışır.
pub fn import(source: &Path, dir: &Path) -> Result<Imported, Text> {
    let raw = fs::read(source).map_err(|e| text!("Dosya okunamadı: {e}", "Could not read the file: {e}"))?;
    let text = String::from_utf8(raw)
        .map_err(|_| text!("Bu dosya bir metin dosyası değil.", "This file is not a text file."))?;
    let text = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");

    let base = source.parent().unwrap_or(Path::new("/"));
    let body = embed_files(&text, base)?;
    if Profile::parse(source, &body).remote.host.is_empty() {
        return Err(text!(
            "Bu dosya bir OpenVPN istemci profili değil: içinde sunucu adresi (remote) yok.",
            "This file is not an OpenVPN client profile: it has no server address (remote).",
        ));
    }

    fs::create_dir_all(dir)
        .map_err(|e| text!("Profil dizini oluşturulamadı: {e}", "Could not create the profile directory: {e}"))?;
    let stem = source.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let path = write_new(dir, &stem, &body)
        .map_err(|e| text!("Profil kaydedilemedi: {e}", "Could not save the profile: {e}"))?;
    Ok(Imported { path, ignored: sanitize(&body).1 })
}

fn embed_files(text: &str, base: &Path) -> Result<String, Text> {
    let mut out = String::with_capacity(text.len());
    let mut error = None;
    walk(text, |line, tok| {
        let tok = if let Line::Directive(tok) = tok { tok } else { Vec::new() };
        let (name, file) = match (tok.first(), tok.get(1)) {
            (Some(n), Some(f)) if f != "[inline]" => (n.as_str(), f.as_str()),
            _ => ("", ""),
        };
        let full = base.join(file);
        if INLINABLE.contains(&name) {
            match fs::read_to_string(&full) {
                Ok(content) => {
                    out.push_str(&format!("<{name}>\n{}\n</{name}>\n", content.trim_end()));
                    if let (true, Some(dir)) = (name == "tls-auth", tok.get(2)) {
                        out.push_str(&format!("key-direction {dir}\n"));
                    }
                }
                Err(_) => {
                    error.get_or_insert_with(|| {
                        let base = base.display();
                        text!(
                            "Profil “{file}” dosyasını istiyor ama {base} içinde bulunamadı.",
                            "The profile needs the file “{file}”, but it was not found in {base}.",
                        )
                    });
                }
            }
        } else if FILE_REFS.contains(&name) && full.exists() {
            out.push_str(&format!("{name} {}\n", crate::mgmt::quote(&full.to_string_lossy())));
        } else {
            out.push_str(line);
            out.push('\n');
        }
    });
    error.map_or(Ok(out), Err)
}

/// Var olan bir profilin üzerine asla yazmaz: "ev", "ev (2)", "ev (3)"…
fn write_new(dir: &Path, stem: &str, body: &str) -> io::Result<PathBuf> {
    for n in 1.. {
        let name = if n == 1 { format!("{stem}.ovpn") } else { format!("{stem} ({n}).ovpn") };
        let path = dir.join(name);
        match fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
            Ok(mut f) => return f.write_all(body.as_bytes()).map(|()| path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPLIT: &str = "client\nproto udp\nremote vpn.example.com 1194\nauth-user-pass\n\
        <key>\nup /bin/kotu\nroute 1.2.3.4\n</key>\n\
        route-nopull\nroute 162.159.128.0 255.255.224.0 vpn_gateway\nroute 162.159.135.232\n";

    fn parse(text: &str) -> Profile {
        Profile::parse(Path::new("/x/Ev Profili.ovpn"), text)
    }

    #[test]
    fn reads_the_useful_parts() {
        let p = parse(SPLIT);
        assert_eq!(p.name, "Ev Profili");
        assert_eq!(p.remote, Remote { host: "vpn.example.com".into(), port: "1194".into(), proto: "UDP".into() });
        assert_eq!(p.routes, 2, "anahtar bloğunun içi sayılmamalı");
        assert!(p.is_split() && p.asks_login);
        assert_eq!(p.summary(Lang::Tr), "Yalnızca 2 adres aralığı");
        assert_eq!(p.summary(Lang::En), "2 address ranges only");
    }

    #[test]
    fn port_and_proto_can_be_separate_lines() {
        let p = parse("remote vpn.example.com\nproto tcp-client\nport 443\n");
        assert_eq!((p.remote.port.as_str(), p.remote.proto.as_str()), ("443", "TCP"));
        assert!(!p.is_split());
    }

    #[test]
    fn pull_filter_also_means_split() {
        let p = parse("remote a\npull-filter ignore redirect-gateway\nroute 1.1.1.1\n");
        assert!(p.is_split());
        assert!(!p.ignores("route 10.0.0.0"));
    }

    #[test]
    fn inline_credentials_are_not_asked_again() {
        assert!(!parse("remote a\nauth-user-pass\n<auth-user-pass>\nu\np\n</auth-user-pass>\n").asks_login);
        assert!(!parse("remote a\nauth-user-pass giris.txt\n").asks_login);
    }

    #[test]
    fn sanitize_catches_every_spelling() {
        let text = "remote a\nup /tmp/x\n  --down /tmp/x\n\"route-up\" /tmp/x\nsetenv opt up /tmp/x\n\
            \\up /tmp/x\nplugin /tmp/x.so\nmanagement 0.0.0.0 1\nuser nobody\n<key>\nup kalmali\n</key>\n";
        let (out, removed) = sanitize(text);
        assert_eq!(removed, ["up", "down", "route-up", "plugin", "management"]);
        assert!(!out.contains("/tmp/x") && !out.contains("0.0.0.0"));
        assert!(out.contains("remote a") && out.contains("user nobody") && out.contains("up kalmali"));
    }

    #[test]
    fn sanitize_sees_past_a_fake_inline_block() {
        // openvpn kapanış etiketinden sonraki satırları yine ayar olarak okur
        let (out, removed) = sanitize("<ca>\nx\n</ca> kuyruk\nup /tmp/x\n<connection>\nremote b\n</connection>\n");
        assert_eq!(removed, ["up"]);
        assert!(out.contains("remote b") && !out.contains("/tmp/x"));
    }

    #[test]
    fn sanitize_is_not_fooled_by_lookalike_blocks() {
        for trick in ["<a b>", "setenv opt <ca>", "<ca> x", "<>", "</ca>"] {
            let (out, removed) = sanitize(&format!("{trick}\nup /tmp/x\n"));
            assert_eq!(removed, ["up"], "{trick}");
            assert!(!out.contains("/tmp/x"));
        }
        assert_eq!(sanitize("\u{feff}up /tmp/x\n").1, ["up"]);
        assert_eq!(sanitize("setenv opt setenv opt up /tmp/x\n").1, ["up"]);
    }

    #[test]
    fn import_embeds_side_files_and_never_overwrites() {
        let tmp = std::env::temp_dir().join(format!("ovpn-tray-test-{}", std::process::id()));
        let (src, dst) = (tmp.join("src"), tmp.join("dst"));
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("ca.crt"), "SERTIFIKA\n").unwrap();
        fs::write(src.join("ta.key"), "ANAHTAR\n").unwrap();
        let file = src.join("is.ovpn");
        fs::write(&file, "\u{feff}remote a 1194\r\nca ca.crt\r\ntls-auth ta.key 1\r\nup x.sh\r\n").unwrap();

        let first = import(&file, &dst).unwrap();
        let text = fs::read_to_string(&first.path).unwrap();
        assert!(text.contains("<ca>\nSERTIFIKA\n</ca>"));
        assert!(text.contains("</tls-auth>\nkey-direction 1"));
        assert_eq!(first.ignored, ["up"]);
        assert_eq!(fs::metadata(&first.path).unwrap().permissions().mode() & 0o777, 0o600);

        let second = import(&file, &dst).unwrap();
        assert_eq!(second.path.file_name().unwrap(), "is (2).ovpn");
        assert_eq!(list(&dst).len(), 2);

        fs::remove_file(src.join("ca.crt")).unwrap();
        assert!(import(&file, &dst).err().unwrap().en.contains("ca.crt"));
        fs::write(&file, "merhaba").unwrap();
        assert!(import(&file, &dst).err().unwrap().en.contains("remote"));
        fs::remove_dir_all(&tmp).unwrap();
    }
}
