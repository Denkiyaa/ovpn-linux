//! OpenVPN yönetim protokolü (bkz. management-notes.txt).
//!
//! Hem anlık bildirimler (`>STATE:…`) hem de `state on all` / `log on all`
//! komutlarının döktüğü geçmiş satırları aynı mesajlara çevrilir. Böylece
//! çalışan bir bağlantıya sonradan bağlanmak da sıfırdan başlamak gibi işlenir.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Connecting,
    Resolve,
    TcpConnect,
    Wait,
    Auth,
    AuthPending,
    GetConfig,
    AssignIp,
    AddRoutes,
    Connected,
    Reconnecting,
    Exiting,
}

impl State {
    fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "CONNECTING" => Self::Connecting,
            "RESOLVE" => Self::Resolve,
            "TCP_CONNECT" => Self::TcpConnect,
            "WAIT" => Self::Wait,
            "AUTH" => Self::Auth,
            "AUTH_PENDING" => Self::AuthPending,
            "GET_CONFIG" => Self::GetConfig,
            "ASSIGN_IP" => Self::AssignIp,
            "ADD_ROUTES" => Self::AddRoutes,
            "CONNECTED" => Self::Connected,
            "RECONNECTING" => Self::Reconnecting,
            "EXITING" => Self::Exiting,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StateChange {
    pub time: u64,
    pub state: State,
    pub detail: String,
    pub local_ip: String,
    pub server_ip: String,
    pub server_port: String,
    pub local_ip6: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Msg {
    State(StateChange),
    Bytes { rx: u64, tx: u64 },
    Log { time: u64, text: String },
    /// openvpn devam etmek için izin bekliyor
    Hold,
    /// `realm`: "Auth", "Private Key", "HTTP Proxy"…
    NeedPassword { realm: String, username: bool, challenge: bool },
    PasswordRejected { realm: String },
    Fatal(String),
    Pid(u32),
}

pub fn parse(line: &str) -> Option<Msg> {
    let line = line.trim_end_matches(['\r', '\n']);
    let Some(rest) = line.strip_prefix('>') else {
        if let Some(pid) = line.strip_prefix("SUCCESS: pid=") {
            return pid.trim().parse().ok().map(Msg::Pid);
        }
        return parse_state(line).or_else(|| parse_log(line));
    };
    let (kind, body) = rest.split_once(':')?;
    match kind {
        "STATE" => parse_state(body),
        "LOG" => parse_log(body),
        "BYTECOUNT" => {
            let (rx, tx) = body.split_once(',')?;
            Some(Msg::Bytes { rx: rx.parse().ok()?, tx: tx.parse().ok()? })
        }
        "HOLD" => Some(Msg::Hold),
        "FATAL" => Some(Msg::Fatal(body.to_owned())),
        "PASSWORD" => parse_password(body),
        _ => None,
    }
}

fn parse_state(body: &str) -> Option<Msg> {
    let mut f = body.split(',');
    let time = f.next()?.parse().ok()?;
    let state = State::parse(f.next()?)?;
    let mut next = || f.next().unwrap_or_default().to_owned();
    let detail = next();
    let local_ip = next();
    let server_ip = next();
    let server_port = next();
    let _local_addr = next();
    let _local_port = next();
    let local_ip6 = next();
    Some(Msg::State(StateChange { time, state, detail, local_ip, server_ip, server_port, local_ip6 }))
}

fn parse_log(body: &str) -> Option<Msg> {
    let mut f = body.splitn(3, ',');
    let time = f.next()?.parse().ok()?;
    let flags = f.next()?;
    if !flags.chars().all(|c| c.is_ascii_uppercase()) {
        return None;
    }
    Some(Msg::Log { time, text: f.next()?.to_owned() })
}

fn parse_password(body: &str) -> Option<Msg> {
    let quoted = |s: &str| s.split('\'').nth(1).map(str::to_owned);
    if let Some(rest) = body.strip_prefix("Need ") {
        Some(Msg::NeedPassword {
            realm: quoted(rest)?,
            username: rest.contains("username/password"),
            challenge: rest.contains(" SC:"),
        })
    } else if let Some(rest) = body.strip_prefix("Verification Failed: ") {
        Some(Msg::PasswordRejected { realm: quoted(rest)? })
    } else {
        None // Auth-Token bilgisi: gizli, hiçbir yerde tutulmaz
    }
}

/// Bir değeri yönetim komutunda güvenle taşımak için tırnaklar. Satır sonları
/// atılır; yoksa parolanın devamı ayrı bir komut olarak çalışırdı.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars().filter(|c| !c.is_control()) {
        if matches!(c, '"' | '\\') {
            out.push('\\');
        }
        out.push(c);
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_and_history_states_parse_the_same() {
        let body = "1766650000,CONNECTED,SUCCESS,10.8.0.19,203.0.113.5,1194,,,fddd::1011";
        let live = parse(&format!(">STATE:{body}")).unwrap();
        assert_eq!(Some(live.clone()), parse(body));
        let Msg::State(s) = live else { panic!() };
        assert_eq!(s.state, State::Connected);
        assert_eq!((s.local_ip.as_str(), s.server_ip.as_str()), ("10.8.0.19", "203.0.113.5"));
        assert_eq!((s.server_port.as_str(), s.local_ip6.as_str()), ("1194", "fddd::1011"));
    }

    #[test]
    fn log_text_keeps_its_commas() {
        assert_eq!(
            parse(">LOG:1766650000,I,PUSH: 'PUSH_REPLY,route 10.0.0.0'"),
            Some(Msg::Log { time: 1766650000, text: "PUSH: 'PUSH_REPLY,route 10.0.0.0'".into() })
        );
        assert_eq!(parse("1766650000,,bos bayrak"), Some(Msg::Log { time: 1766650000, text: "bos bayrak".into() }));
    }

    #[test]
    fn passwords() {
        assert_eq!(
            parse(">PASSWORD:Need 'Auth' username/password"),
            Some(Msg::NeedPassword { realm: "Auth".into(), username: true, challenge: false })
        );
        assert_eq!(
            parse(">PASSWORD:Need 'Private Key' password"),
            Some(Msg::NeedPassword { realm: "Private Key".into(), username: false, challenge: false })
        );
        assert_eq!(
            parse(">PASSWORD:Verification Failed: 'Auth'"),
            Some(Msg::PasswordRejected { realm: "Auth".into() })
        );
        assert_eq!(parse(">PASSWORD:Auth-Token:gizli"), None);
    }

    #[test]
    fn other_lines() {
        assert_eq!(parse(">BYTECOUNT:10,20"), Some(Msg::Bytes { rx: 10, tx: 20 }));
        assert_eq!(parse(">HOLD:Waiting for hold release:0"), Some(Msg::Hold));
        assert_eq!(parse("SUCCESS: pid=42"), Some(Msg::Pid(42)));
        assert_eq!(parse("END"), None);
        assert_eq!(parse("SUCCESS: real-time state notification set to ON"), None);
    }

    #[test]
    fn quoting_cannot_inject_a_second_command() {
        assert_eq!(quote(r#"a"b\c"#), r#""a\"b\\c""#);
        assert_eq!(quote("x\nsignal SIGTERM"), "\"xsignal SIGTERM\"");
    }
}
