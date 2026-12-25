//! Sayıların ekranda okunur hali (Türkçe ondalık virgülüyle).

/// 1536 -> "1,5 KB"
pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = n as f64;
    let mut unit = 0;
    // 999,95 yuvarlanınca "1000,0" olmasın diye eşik 1024 değil 999,95
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit]).replace('.', ",")
    }
}

pub fn rate(bytes_per_sec: f64) -> String {
    format!("{}/sn", bytes(bytes_per_sec.max(0.0) as u64))
}

/// 3725 -> "1:02:05", 65 -> "01:05"
pub fn duration(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match h {
        0 => format!("{m:02}:{s:02}"),
        1..=23 => format!("{h}:{m:02}:{s:02}"),
        _ => format!("{} gün {}:{m:02}:{s:02}", h / 24, h % 24),
    }
}

/// Adımların yanında duran kısa süre: "0,4 sn"
pub fn step_time(secs: f64) -> String {
    format!("{secs:.1} sn").replace('.', ",")
}

/// Unix saniyesini yerel saatle "14:03:27" yapar.
pub fn clock(unix: u64) -> String {
    let t = unix as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: iki gösterici de bu fonksiyonun yerel değişkenlerine ait
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return String::new();
    }
    format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_scale_and_use_turkish_decimals() {
        assert_eq!(bytes(0), "0 B");
        assert_eq!(bytes(999), "999 B");
        assert_eq!(bytes(1536), "1,5 KB");
        assert_eq!(bytes(1023), "1,0 KB");
        assert_eq!(bytes(5 * 1024 * 1024), "5,0 MB");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(65), "01:05");
        assert_eq!(duration(3725), "1:02:05");
        assert_eq!(duration(90_000), "1 gün 1:00:00");
    }
}
