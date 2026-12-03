//! Number, size and date formatting.

pub fn size(b: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if v >= 100.0 {
        format!("{v:.0} {}", UNITS[i])
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// Size in a chosen unit with a chosen number of decimals.
/// `Unit::Auto` picks the unit, like `size`.
pub fn size_in(b: u64, unit: crate::settings::Unit, decimals: u8) -> String {
    use crate::settings::Unit;
    let d = decimals.min(3) as usize;
    let (v, label) = match unit {
        Unit::Auto => {
            const UNITS: [&str; 5] = ["Bytes", "KB", "MB", "GB", "TB"];
            if b < 1024 {
                return format!("{b} Bytes");
            }
            let mut v = b as f64;
            let mut i = 0;
            while v >= 1024.0 && i < UNITS.len() - 1 {
                v /= 1024.0;
                i += 1;
            }
            (v, UNITS[i])
        }
        Unit::B => return format!("{} Bytes", count(b)),
        u => (b as f64 / u.bytes() as f64, u.label()),
    };
    format!("{v:.d$} {label}")
}

pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn date(secs: i64) -> String {
    use chrono::{Local, TimeZone};
    if secs == 0 {
        return "—".into();
    }
    match Local.timestamp_opt(secs, 0).single() {
        Some(d) => d.format("%d/%m/%Y %H:%M").to_string(),
        None => "—".into(),
    }
}

/// Shorten long names for tight spaces.
pub fn short(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536), "1.5 KB");
        assert_eq!(size(150 * 1024 * 1024), "150 MB");
        assert_eq!(count(1234567), "1,234,567");
        assert_eq!(count(12), "12");
        assert_eq!(short("abcdef", 4), "abc…");
        use crate::settings::Unit;
        assert_eq!(size_in(1536, Unit::Auto, 1), "1.5 KB");
        assert_eq!(size_in(1536, Unit::Auto, 2), "1.50 KB");
        assert_eq!(size_in(3 << 30, Unit::MB, 0), "3072 MB");
        assert_eq!(size_in(12345, Unit::B, 0), "12,345 Bytes");
        assert_eq!(size_in(10, Unit::Auto, 1), "10 Bytes");
    }
}
