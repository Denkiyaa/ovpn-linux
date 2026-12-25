//! Tek kopya çalışma: ikinci kez açılırsa ilk kopyanın penceresi gösterilir.

use std::io::{self, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::Duration;

use crate::paths;

pub enum Instance {
    First(UnixListener),
    AlreadyRunning,
}

pub fn acquire() -> io::Result<Instance> {
    let dir = paths::runtime_dir();
    paths::ensure_private_dir(&dir)?;
    let sock = dir.join("ui.sock");
    if let Ok(mut other) = UnixStream::connect(&sock) {
        other.write_all(b"show")?;
        return Ok(Instance::AlreadyRunning);
    }
    // Kimse dinlemiyor: önceki çalışmadan kalmış soket dosyası
    match std::fs::remove_file(&sock) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    UnixListener::bind(&sock).map(Instance::First)
}

/// Başka kopyalar açılmaya çalıştıkça `on_show` çağrılır.
pub fn serve(listener: UnixListener, on_show: impl Fn() + Send + 'static) {
    std::thread::spawn(move || {
        for mut conn in listener.incoming().flatten() {
            let mut buf = [0u8; 4];
            let _ = conn.set_read_timeout(Some(Duration::from_secs(1)));
            if conn.read_exact(&mut buf).is_ok() && &buf == b"show" {
                on_show();
            }
        }
    });
}
