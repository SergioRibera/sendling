//! Human-readable sizes, rates and times.

use std::time::{Duration, SystemTime};

/// `24.3 MB`, decimal units like the OS file managers.
#[must_use]
#[expect(clippy::cast_precision_loss, reason = "display only")]
pub(crate) fn bytes(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{bytes} B")
    } else if value >= 100.0 {
        format!("{value:.0} {}", UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// `58 MB/s`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "display only"
)]
pub(crate) fn rate(transferred: u64, elapsed: Duration) -> Option<String> {
    let seconds = elapsed.as_secs_f64();
    (seconds >= 0.5 && transferred > 0)
        .then(|| format!("{}/s", bytes((transferred as f64 / seconds) as u64)))
}

/// `about 1 s left`.
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "display only"
)]
pub(crate) fn remaining(transferred: u64, total: u64, elapsed: Duration) -> Option<String> {
    let seconds = elapsed.as_secs_f64();
    if seconds < 1.0 || transferred == 0 || transferred >= total {
        return None;
    }
    let left = (total - transferred) as f64 * seconds / transferred as f64;
    Some(format!(
        "about {} left",
        duration(Duration::from_secs(left.ceil() as u64))
    ))
}

/// `2 s`, `3 min`, `1 h`.
#[must_use]
pub(crate) fn duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("{} s", seconds.max(1)),
        60..3600 => format!("{} min", seconds / 60),
        _ => format!("{} h", seconds / 3600),
    }
}

/// `2 min ago`, `Yesterday`.
#[must_use]
pub(crate) fn ago(at: SystemTime) -> String {
    let seconds = at.elapsed().map_or(0, |elapsed| elapsed.as_secs());
    match seconds {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", seconds / 60),
        3600..86_400 => format!("{} h ago", seconds / 3600),
        86_400..172_800 => "Yesterday".to_owned(),
        _ => format!("{} days ago", seconds / 86_400),
    }
}

/// Items in a share, `1 item` / `5 items`.
#[must_use]
pub(crate) fn items(count: usize) -> String {
    if count == 1 {
        "1 item".to_owned()
    } else {
        format!("{count} items")
    }
}

/// `4 8 2 1`: the PIN spaced for reading aloud.
#[must_use]
pub(crate) fn pin(pin: &str) -> String {
    pin.chars().map(String::from).collect::<Vec<_>>().join(" ")
}

/// Whether a received text is a link worth opening.
#[must_use]
pub(crate) fn is_link(text: &str) -> bool {
    let text = text.trim();
    (text.starts_with("https://") || text.starts_with("http://"))
        && !text.contains(char::is_whitespace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(24_300_000), "24.3 MB");
        assert_eq!(bytes(412_000_000_000), "412 GB");
    }

    #[test]
    fn pins_and_links() {
        assert_eq!(pin("4821"), "4 8 2 1");
        assert!(is_link("https://github.com/SergioRibera/sendling"));
        assert!(!is_link("hello https://x"));
    }

    #[test]
    fn durations() {
        assert_eq!(duration(Duration::from_secs(0)), "1 s");
        assert_eq!(duration(Duration::from_secs(150)), "2 min");
    }
}
