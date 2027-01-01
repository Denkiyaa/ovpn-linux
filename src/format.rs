//! Sayıların ekranda okunur hali, seçilen dilin ondalık işaretiyle.

use crate::i18n::Lang;

/// Türkçede ondalık virgül kullanılır
fn decimal(value: f64, lang: Lang) -> String {
    let text = format!("{value:.1}");
    lang.pick(text.replace('.', ","), text)
}

/// 1536 -> "1,5 KB", İngilizcede "1.5 KB"
pub fn bytes(n: u64, lang: Lang) -> String {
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
        format!("{} {}", decimal(value, lang), UNITS[unit])
    }
}

pub fn rate(bytes_per_sec: f64, lang: Lang) -> String {
    format!("{}/{}", bytes(bytes_per_sec.max(0.0) as u64, lang), lang.pick("sn", "s"))
}

/// 3725 -> "1:02:05", 65 -> "01:05"
pub fn duration(secs: u64, lang: Lang) -> String {
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match h {
        0 => format!("{m:02}:{s:02}"),
        1..=23 => format!("{h}:{m:02}:{s:02}"),
        _ => format!("{}{} {}:{m:02}:{s:02}", h / 24, lang.pick(" gün", "d"), h % 24),
    }
}

/// Adımların yanında duran kısa süre: "0,4 sn"
pub fn step_time(secs: f64, lang: Lang) -> String {
    format!("{} {}", decimal(secs, lang), lang.pick("sn", "s"))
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
    fn bytes_scale_and_use_local_decimals() {
        assert_eq!(bytes(0, Lang::Tr), "0 B");
        assert_eq!(bytes(999, Lang::Tr), "999 B");
        assert_eq!(bytes(1536, Lang::Tr), "1,5 KB");
        assert_eq!(bytes(1023, Lang::Tr), "1,0 KB");
        assert_eq!(bytes(5 * 1024 * 1024, Lang::Tr), "5,0 MB");
        assert_eq!(bytes(1536, Lang::En), "1.5 KB");
        assert_eq!(rate(1536.0, Lang::Tr), "1,5 KB/sn");
        assert_eq!(rate(1536.0, Lang::En), "1.5 KB/s");
    }

    #[test]
    fn durations() {
        assert_eq!(duration(65, Lang::Tr), "01:05");
        assert_eq!(duration(3725, Lang::Tr), "1:02:05");
        assert_eq!(duration(90_000, Lang::Tr), "1 gün 1:00:00");
        assert_eq!(duration(90_000, Lang::En), "1d 1:00:00");
    }
}
