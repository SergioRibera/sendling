//! A single redrawn progress line on stderr.

use std::io::Write as _;
use std::time::{Duration, Instant};

use sendling_share::Progress;

/// Redraws are throttled; a fast LAN delivers thousands of chunks a second.
const REDRAW_EVERY: Duration = Duration::from_millis(200);
/// Seconds of transfer before a rate is shown.
const MIN_RATE_WINDOW: f64 = 0.5;

#[derive(Debug, Default)]
pub(crate) struct ProgressLine {
    started: Option<Instant>,
    last_draw: Option<Instant>,
    last: Option<Progress>,
}

impl ProgressLine {
    pub(crate) fn update(&mut self, progress: Progress) {
        let now = Instant::now();
        let started = *self.started.get_or_insert(now);
        self.last = Some(progress);
        let complete = progress.transferred >= progress.total;
        if !complete
            && self
                .last_draw
                .is_some_and(|drawn| now.duration_since(drawn) < REDRAW_EVERY)
        {
            return;
        }
        self.last_draw = Some(now);
        let elapsed = now.duration_since(started).as_secs_f64();
        // The first chunks arrive before a rate means anything.
        let rate = if elapsed < MIN_RATE_WINDOW {
            "…".to_owned()
        } else {
            #[expect(
                clippy::cast_precision_loss,
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "display only"
            )]
            let per_second = (progress.transferred as f64 / elapsed) as u64;
            format!("{}/s", bytes(per_second))
        };
        eprint!(
            "\r  {:>5.1}%  {} / {}  {rate}   ",
            progress.fraction() * 100.0,
            bytes(progress.transferred),
            bytes(progress.total),
        );
        let _ = std::io::stderr().flush();
    }

    /// End the line, if one was drawn.
    pub(crate) fn finish(&self) {
        if self.last_draw.is_some() {
            eprintln!();
        }
    }
}

/// Human-readable size: `512 B`, `1.4 MiB`, `2.0 GiB`.
pub(crate) fn bytes(count: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    #[expect(clippy::cast_precision_loss, reason = "display only")]
    let mut value = count as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{count} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_read_well() {
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(1536), "1.5 KiB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024), "3.0 GiB");
    }
}
