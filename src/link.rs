//! Bağlantının durumu. Yönetim soketinden gelen mesajları işler, ekranda
//! gösterilecek her şeyi tutar. G/Ç yapmaz, bu yüzden tamamı test edilebilir.

use std::collections::VecDeque;
use std::time::Instant;

use crate::i18n::{Text, text};
use crate::mgmt::{Msg, State};
use crate::profile::Profile;

pub const HISTORY: usize = 60;
const MAX_LOG: usize = 1000;

fn rejected() -> Text {
    text!(
        "Sunucu bağlantıyı kabul etmedi. Profilin süresi dolmuş ya da iptal edilmiş olabilir.",
        "The server refused the connection. The profile may have expired or been revoked.",
    )
}

/// Bağlanma adımları: (Türkçe, İngilizce)
pub const STEPS: [(&str, &str); 5] = [
    ("Sunucuya ulaşılıyor", "Reaching the server"),
    ("Kimlik doğrulanıyor", "Authenticating"),
    ("Ayarlar alınıyor", "Getting settings"),
    ("Tünel açılıyor", "Opening the tunnel"),
    ("Rotalar ekleniyor", "Adding routes"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Connecting,
    Connected,
    Reconnecting,
    Disconnecting,
    Failed,
}

impl Phase {
    /// Çalışan bir openvpn süreci var mı?
    pub fn is_active(self) -> bool {
        !matches!(self, Phase::Idle | Phase::Failed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub time: u64,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Link {
    pub phase: Phase,
    /// Üzerinde çalışılan adım; `STEPS.len()` ise hepsi bitti
    pub step: usize,
    /// Biten adımların saniye cinsinden süresi
    pub step_secs: [Option<f64>; STEPS.len()],
    step_since: Option<Instant>,
    pub local_ip: String,
    pub server: String,
    /// Bağlantının kurulduğu an (unix saniyesi)
    pub since: Option<u64>,
    pub all_traffic: bool,
    pub routes: usize,
    pub rx: u64,
    pub tx: u64,
    last_bytes: Option<Instant>,
    /// Son saniyelerin (indirme, yükleme) hızı, bayt/sn
    pub history: VecDeque<(f64, f64)>,
    pub log: VecDeque<LogLine>,
    /// Kullanıcıya gösterilecek son sorun
    pub problem: Option<Text>,
}

impl Link {
    pub fn start(profile: &Profile, now: Instant) -> Self {
        Link {
            phase: Phase::Connecting,
            step_since: Some(now),
            routes: profile.routes,
            all_traffic: profile.redirect_gateway,
            ..Default::default()
        }
    }

    pub fn rate(&self) -> (f64, f64) {
        self.history.back().copied().unwrap_or_default()
    }

    pub fn fail(&mut self, reason: Text) {
        self.phase = Phase::Failed;
        self.problem = Some(reason);
    }

    /// openvpn süreci sona erdi.
    pub fn ended(&mut self) {
        if self.phase == Phase::Disconnecting {
            self.phase = Phase::Idle;
            self.problem = None;
        } else if self.phase != Phase::Failed {
            let reason = self.problem.take();
            self.fail(reason.unwrap_or_else(|| {
                text!(
                    "OpenVPN beklenmedik şekilde kapandı. Ayrıntılar günlükte.",
                    "OpenVPN closed unexpectedly. See the log for details.",
                )
            }));
        }
    }

    pub fn apply(&mut self, msg: &Msg, profile: &Profile, now: Instant) {
        match msg {
            Msg::State(s) => self.on_state(s, now),
            Msg::Bytes { rx, tx } => self.on_bytes(*rx, *tx, now),
            Msg::Log { time, text } => self.on_log(*time, text, profile),
            Msg::Fatal(text) => {
                self.push_log(0, text);
                self.problem = Some(explain(text).unwrap_or_else(|| Text::raw(text)));
            }
            Msg::PasswordRejected { realm } => {
                self.problem = Some(match realm.as_str() {
                    "Private Key" => text!("Anahtar parolası yanlış.", "The key password is wrong."),
                    "Auth" if profile.asks_login => text!(
                        "Sunucu kullanıcı adını veya parolayı kabul etmedi.",
                        "The server did not accept the username or password.",
                    ),
                    "Auth" => rejected(),
                    other => text!("Kimlik doğrulama reddedildi: {other}", "Authentication failed: {other}"),
                });
            }
            Msg::Hold | Msg::NeedPassword { .. } | Msg::Pid(_) => {}
        }
    }

    fn go_to(&mut self, step: usize, now: Instant) {
        if step > self.step {
            let took = self.step_since.map(|t| now.duration_since(t).as_secs_f64());
            self.step_secs[self.step] = took;
            self.step_since = Some(now);
        }
        self.step = step;
    }

    fn on_state(&mut self, s: &crate::mgmt::StateChange, now: Instant) {
        if self.phase == Phase::Disconnecting {
            return;
        }
        match s.state {
            State::Connecting | State::Resolve | State::TcpConnect | State::Wait => self.go_to(0, now),
            State::Auth | State::AuthPending => self.go_to(1, now),
            State::GetConfig => self.go_to(2, now),
            State::AssignIp => {
                self.go_to(3, now);
                self.local_ip.clone_from(&s.local_ip);
            }
            State::AddRoutes => self.go_to(4, now),
            State::Connected => {
                self.go_to(STEPS.len(), now);
                self.phase = Phase::Connected;
                self.since = Some(s.time);
                self.problem = None;
                if !s.local_ip.is_empty() {
                    self.local_ip.clone_from(&s.local_ip);
                }
                self.server = match (s.server_ip.as_str(), s.server_port.as_str()) {
                    ("", _) => String::new(),
                    (ip, "") => ip.into(),
                    (ip, port) if ip.contains(':') => format!("[{ip}]:{port}"),
                    (ip, port) => format!("{ip}:{port}"),
                };
                if s.detail == "ERROR" || s.detail == "ROUTE_ERROR" {
                    self.problem = Some(text!(
                        "Bağlandı, ama bazı rotalar eklenemedi. Ayrıntılar günlükte.",
                        "Connected, but some routes could not be added. See the log for details.",
                    ));
                }
            }
            State::Reconnecting => {
                // Hiç kurulmamış bir bağlantı "yeniden" kurulmaz, hâlâ ilk denemededir
                if self.phase == Phase::Connected {
                    self.phase = Phase::Reconnecting;
                }
                self.step = 0;
                self.step_secs = Default::default();
                self.step_since = Some(now);
                self.since = None;
                self.last_bytes = None;
                self.history.clear();
                if let Some(why) = reconnect_reason(&s.detail) {
                    self.problem = Some(why);
                }
            }
            // Neden kapandığını asıl `ended` söyler
            State::Exiting => {}
        }
    }

    fn on_bytes(&mut self, rx: u64, tx: u64, now: Instant) {
        if let Some(last) = self.last_bytes {
            let secs = now.duration_since(last).as_secs_f64().max(0.001);
            // openvpn yeniden bağlanınca sayaçlar sıfırdan başlayabilir
            let delta = |new: u64, old: u64| if new >= old { new - old } else { new } as f64 / secs;
            self.history.push_back((delta(rx, self.rx), delta(tx, self.tx)));
            if self.history.len() > HISTORY {
                self.history.pop_front();
            }
        }
        (self.rx, self.tx, self.last_bytes) = (rx, tx, Some(now));
    }

    fn on_log(&mut self, time: u64, text: &str, profile: &Profile) {
        if let Some(reply) = text.split_once("PUSH_REPLY,").map(|(_, r)| r.trim_end_matches('\'')) {
            let accepted = || reply.split(',').filter(|o| !profile.ignores(o));
            self.all_traffic = profile.redirect_gateway || accepted().any(|o| o.starts_with("redirect-gateway"));
            self.routes = profile.routes
                + accepted().filter(|o| o.starts_with("route ") || o.starts_with("route-ipv6 ")).count();
        }
        if self.phase != Phase::Connected
            && self.phase != Phase::Disconnecting
            && let Some(why) = explain(text)
        {
            self.problem = Some(why);
        }
        // Kendi komutlarımızın yankısı; kullanıcıya bir şey söylemez
        if !text.starts_with("MANAGEMENT: ") {
            self.push_log(time, text);
        }
    }

    fn push_log(&mut self, time: u64, text: &str) {
        self.log.push_back(LogLine { time, text: text.to_owned() });
        if self.log.len() > MAX_LOG {
            self.log.pop_front();
        }
    }
}

fn reconnect_reason(detail: &str) -> Option<Text> {
    Some(match detail {
        "ping-restart" => text!(
            "Sunucudan yanıt gelmiyor, bağlantı yenileniyor.",
            "The server stopped responding, renewing the connection.",
        ),
        "tls-error" => text!(
            "Sunucu yanıt vermedi, yeniden deneniyor. Port engelli ya da sunucu kapalı olabilir.",
            "The server did not respond, trying again. The port may be blocked or the server may be down.",
        ),
        "connection-reset" => text!(
            "Sunucu bağlantıyı kapattı, yeniden deneniyor.",
            "The server closed the connection, trying again.",
        ),
        "network-change" => text!(
            "Ağ değişti, yeniden bağlanılıyor.",
            "The network changed, reconnecting.",
        ),
        // Asıl nedeni günlük ya da parola mesajı zaten söylemiştir
        _ => return None,
    })
}

/// Bilinen openvpn hatalarını ne yapılacağını söyleyen bir cümleye çevirir.
pub fn explain(line: &str) -> Option<Text> {
    let has = |s: &str| line.contains(s);
    Some(if let Some((_, rest)) = line.split_once("Cannot resolve host address: ") {
        let host = rest.split([':', ' ']).next().unwrap_or(rest);
        text!(
            "“{host}” adresi bulunamadı. İnternet bağlantını ve DNS ayarını kontrol et.",
            "Could not find the address “{host}”. Check your internet connection and DNS settings.",
        )
    } else if has("TLS key negotiation failed") {
        text!(
            "Sunucu yanıt vermiyor. Port engelli ya da sunucu kapalı olabilir.",
            "The server is not responding. The port may be blocked or the server may be down.",
        )
    } else if has("AUTH_FAILED") {
        rejected()
    } else if has("certificate has expired") {
        text!(
            "Sertifikanın süresi dolmuş. Yeni bir profil gerekiyor.",
            "The certificate has expired. You need a new profile.",
        )
    } else if has("certificate is not yet valid") {
        text!(
            "Sertifika henüz geçerli değil. Bilgisayarın saatini kontrol et.",
            "The certificate is not valid yet. Check your computer's clock.",
        )
    } else if has("VERIFY ERROR") || has("VERIFY KU ERROR") || has("VERIFY EKU ERROR") {
        text!(
            "Sunucunun sertifikası doğrulanamadı.",
            "The server's certificate could not be verified.",
        )
    } else if has("packet HMAC authentication failed") || has("tls-crypt unwrap error") {
        text!(
            "Profildeki TLS anahtarı sunucuyla eşleşmiyor.",
            "The TLS key in the profile does not match the server.",
        )
    } else if has("Cannot open TUN/TAP") || has("Cannot allocate TUN/TAP") {
        text!(
            "Tünel aygıtı açılamadı. “tun” çekirdek modülü yüklü olmayabilir.",
            "The tunnel device could not be opened. The “tun” kernel module may not be loaded.",
        )
    } else if has("Network is unreachable") || has("Network unreachable") {
        text!(
            "Ağa ulaşılamıyor. İnternet bağlantını kontrol et.",
            "The network is unreachable. Check your internet connection.",
        )
    } else if let Some((_, rest)) = line.split_once("Options error: ").filter(|_| !has("[PUSH-OPTIONS]")) {
        // [PUSH-OPTIONS]: route-nopull'un sunucu rotalarını reddetmesi, hata değil
        text!("Profilde sorun var: {rest}", "There is a problem in the profile: {rest}")
    } else {
        return None;
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mgmt::parse;
    use std::path::Path;
    use std::time::Duration;

    fn feed(link: &mut Link, p: &Profile, t0: Instant, lines: &[(u64, &str)]) {
        for (ms, line) in lines {
            link.apply(&parse(line).unwrap(), p, t0 + Duration::from_millis(*ms));
        }
    }

    fn profile(text: &str) -> Profile {
        Profile::parse(Path::new("ev.ovpn"), text)
    }

    const CONNECT: &[(u64, &str)] = &[
        (0, ">STATE:100,RESOLVE,,,,,,"),
        (100, ">STATE:100,WAIT,,,,,,"),
        (400, ">STATE:100,AUTH,,,,,,"),
        (900, ">STATE:101,GET_CONFIG,,,,,,"),
        (1000, ">LOG:101,,PUSH: Received control message: 'PUSH_REPLY,redirect-gateway def1,route 10.9.0.0 255.255.0.0,ping 10'"),
        (1100, ">STATE:101,ASSIGN_IP,,10.8.0.6,,,,"),
        (1200, ">STATE:101,ADD_ROUTES,,,,,,"),
        (1300, ">STATE:102,CONNECTED,SUCCESS,10.8.0.6,203.0.113.5,1194,,"),
    ];

    #[test]
    fn steps_follow_the_real_states_with_real_times() {
        let p = profile("remote a\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, &CONNECT[..4]);
        assert_eq!((l.phase, l.step), (Phase::Connecting, 2));
        assert_eq!(l.step_secs[0].map(|s| (s * 10.0).round()), Some(4.0));
        assert_eq!(l.step_secs[2], None);
        feed(&mut l, &p, t0, &CONNECT[4..]);
        assert_eq!((l.phase, l.step, l.since), (Phase::Connected, STEPS.len(), Some(102)));
        assert_eq!((l.local_ip.as_str(), l.server.as_str()), ("10.8.0.6", "203.0.113.5:1194"));
        assert!(l.all_traffic && l.routes == 1);
    }

    #[test]
    fn split_profiles_ignore_pushed_routes() {
        let p = profile("remote a\nroute-nopull\nroute 1.1.1.1\nroute 1.0.0.1\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, CONNECT);
        assert!(!l.all_traffic);
        assert_eq!(l.routes, 2);
    }

    #[test]
    fn rates_survive_a_counter_reset() {
        let p = profile("remote a\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, &[(0, ">BYTECOUNT:1000,500"), (1000, ">BYTECOUNT:3000,600")]);
        assert_eq!(l.rate(), (2000.0, 100.0));
        feed(&mut l, &p, t0, &[(2000, ">BYTECOUNT:300,50")]);
        assert_eq!(l.rate(), (300.0, 50.0));
    }

    #[test]
    fn user_disconnect_is_not_an_error() {
        let p = profile("remote a\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, CONNECT);
        l.phase = Phase::Disconnecting;
        feed(&mut l, &p, t0, &[(9000, ">STATE:110,EXITING,SIGTERM,,,,,")]);
        l.ended();
        assert_eq!((l.phase, l.problem.clone()), (Phase::Idle, None));
    }

    #[test]
    fn a_dying_process_reports_why() {
        let p = profile("remote a\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, &[(0, ">LOG:1,N,AUTH: Received control message: AUTH_FAILED"), (1, ">STATE:1,EXITING,auth-failure,,,,,")]);
        l.ended();
        assert_eq!(l.phase, Phase::Failed);
        assert!(l.problem.unwrap().tr.contains("kabul etmedi"));
    }

    #[test]
    fn reconnect_clears_progress_and_then_recovers() {
        let p = profile("remote a\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, CONNECT);
        feed(&mut l, &p, t0, &[(5000, ">STATE:120,RECONNECTING,ping-restart,,,,,")]);
        assert_eq!((l.phase, l.step, l.since), (Phase::Reconnecting, 0, None));
        assert!(l.problem.is_some());
        feed(&mut l, &p, t0 + Duration::from_secs(6), CONNECT);
        assert_eq!((l.phase, l.problem.clone()), (Phase::Connected, None));
    }

    #[test]
    fn a_failed_first_attempt_is_still_connecting() {
        let p = profile("remote a\n");
        let t0 = Instant::now();
        let mut l = Link::start(&p, t0);
        feed(&mut l, &p, t0, &[(0, ">STATE:1,WAIT,,,,,,"), (9, ">STATE:60,RECONNECTING,tls-error,,,,,")]);
        assert_eq!(l.phase, Phase::Connecting);
        assert!(l.problem.unwrap().tr.contains("yanıt vermedi"));
    }

    #[test]
    fn rejections_only_blame_the_password_when_there_is_one() {
        let t0 = Instant::now();
        for (text, expected) in [("remote a\nauth-user-pass\n", "parolayı"), ("remote a\n", "iptal")] {
            let p = profile(text);
            let mut l = Link::start(&p, t0);
            feed(&mut l, &p, t0, &[(0, ">PASSWORD:Verification Failed: 'Auth'")]);
            assert!(l.problem.unwrap().tr.contains(expected));
        }
    }

    #[test]
    fn dns_errors_name_the_host() {
        let e = explain("RESOLVE: Cannot resolve host address: vpn.example.com:1194 (Name or service not known)");
        let e = e.unwrap();
        assert!(e.tr.starts_with("“vpn.example.com”") && e.en.contains("“vpn.example.com”"));
        assert_eq!(explain("Initialization Sequence Completed"), None);
        assert_eq!(explain("Options error: option 'route' cannot be used in this context ([PUSH-OPTIONS])"), None);
        assert!(explain("Options error: Unrecognized option or missing parameter(s) in x:3: foo").is_some());
    }
}
