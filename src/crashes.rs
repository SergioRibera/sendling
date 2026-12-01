//! Crash reports through sismo, only while the user has them on in
//! Settings. Sismo then keeps a short history of what Sendling did (logs
//! at info and up, spans) in memory; it reaches the disk only when
//! Sendling panics or dies on a fatal signal, and the next start offers
//! to report it. Logs that name files, devices, addresses or networks
//! stay at debug, below what is recorded, and the session names the OS
//! instead of the computer. Turning reports off deletes the saved ones.

use std::fmt::Write as _;
use std::fs::File;
use std::path::{Path, PathBuf};

use sismo::format::{Event, FileReader, ReadOutcome, Record};

/// What the history keeps: Sendling's own crates at info, the rest only
/// when it warns.
const FILTER: &str = "warn,sendling=info,sendling_ble=info,sendling_connections=info,\
                      sendling_share=info,sendling_ukey2=info,sendling_wifi=info";
/// The last few minutes of a busy session.
const HISTORY_BYTES: usize = 8 * 1024 * 1024;
const NEW_ISSUE: &str = "https://github.com/SergioRibera/sendling/issues/new";
/// Backtrace text kept in the issue; the URL has to stay short.
const BACKTRACE_CHARS: usize = 3000;

/// Fatal signals and exceptions, by the name sismo gives their dumps.
const SIGNALS: [(&str, &str); 9] = [
    ("sigsegv", "SIGSEGV (invalid memory access)"),
    ("sigbus", "SIGBUS (bus error)"),
    ("sigill", "SIGILL (illegal instruction)"),
    ("sigfpe", "SIGFPE (arithmetic error)"),
    ("sigabrt", "SIGABRT (aborted)"),
    ("access-violation", "access violation"),
    ("stack-overflow", "stack overflow"),
    ("illegal-instruction", "illegal instruction"),
    ("divide-by-zero", "division by zero"),
];

/// Start or stop recording, as the setting says.
pub(crate) fn set_enabled(on: bool) {
    if on {
        start();
    } else {
        stop();
    }
}

fn start() {
    if sismo::handle().is_some() {
        return;
    }
    let config = sismo::config!()
        .device(std::env::consts::OS)
        .filter(FILTER)
        .flight_recorder(HISTORY_BYTES)
        .capture_crashes(true);
    if let Err(err) = sismo::install(config) {
        log::warn!("crash reports unavailable: {err}");
    }
}

fn stop() {
    let Some(handle) = sismo::handle() else {
        return;
    };
    let reports = handle.crash_reports();
    handle.shutdown();
    for report in reports {
        if let Err(err) = std::fs::remove_file(&report.path) {
            log::warn!("cannot delete a crash report: {err}");
        }
    }
}

/// How the last run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Crash {
    /// The report sismo wrote.
    pub(crate) report: PathBuf,
    /// When, in nanoseconds since the Unix epoch.
    pub(crate) written_ns: u64,
    /// "a panic: index out of bounds", "SIGSEGV (invalid memory access)".
    pub(crate) what: String,
    panic: Option<Panic>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Panic {
    message: String,
    location: String,
    backtrace: String,
}

impl Crash {
    /// The newest report written after `seen_ns`; blocking (it reads the
    /// report for the panic message).
    pub(crate) fn newest_after(seen_ns: u64) -> Option<Self> {
        let handle = sismo::handle()?;
        let report = handle
            .crash_reports()
            .into_iter()
            .find(|report| report.written_unix_ns > seen_ns)?;
        let panic = report
            .name
            .ends_with("-panic.sismo")
            .then(|| read_panic(&report.path));
        let what = match &panic {
            Some(Some(panic)) => format!("a panic: {}", first_line(&panic.message)),
            Some(None) => "a panic".to_owned(),
            None => SIGNALS
                .iter()
                .find(|(name, _)| report.name.ends_with(&format!("-{name}-crash.sismo")))
                .map_or_else(|| "a crash".to_owned(), |(_, what)| (*what).to_owned()),
        };
        Some(Self {
            report: report.path,
            written_ns: report.written_unix_ns,
            what,
            panic: panic.flatten(),
        })
    }

    #[cfg(test)]
    pub(crate) fn sample(what: &str) -> Self {
        Self {
            report: PathBuf::from(
                "/home/sergio/.local/state/sendling/sismo/sendling-1-sigsegv-crash.sismo",
            ),
            written_ns: 1,
            what: what.to_owned(),
            panic: None,
        }
    }

    /// The folder holding the report.
    pub(crate) fn folder(&self) -> &Path {
        self.report.parent().unwrap_or(&self.report)
    }

    /// A new GitHub issue, filled in: version, OS, what happened and the
    /// panic's backtrace. The report itself is attached by hand.
    pub(crate) fn issue_url(&self) -> String {
        let title = format!("Crash: {}", truncate(&self.what, 80));
        let mut body = String::new();
        body.push_str("**What were you doing when Sendling closed?**\n\n\n\n");
        body.push_str("**Crash**\n\n");
        let _ = writeln!(body, "- Sendling {}", env!("CARGO_PKG_VERSION"));
        let _ = writeln!(
            body,
            "- {} {}",
            std::env::consts::OS,
            std::env::consts::ARCH
        );
        let _ = writeln!(body, "- {}", self.what);
        if let Some(panic) = &self.panic {
            let _ = write!(
                body,
                "\n```\n{}\nat {}\n\n{}\n```\n",
                panic.message,
                panic.location,
                truncate(&panic.backtrace, BACKTRACE_CHARS)
            );
        }
        let name = self
            .report
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let _ = write!(
            body,
            "\n**Crash report**\n\nAttach `{name}` from the folder Sendling opened. It holds \
             the last minutes of what Sendling did, without file names, device names or \
             addresses.\n"
        );
        format!(
            "{NEW_ISSUE}?title={}&body={}",
            percent_encode(&title),
            percent_encode(&body)
        )
    }
}

fn read_panic(path: &Path) -> Option<Panic> {
    let reader = FileReader::new(File::open(path).ok()?).ok()?;
    reader
        .flat_map(|outcome| match outcome {
            ReadOutcome::Chunk(records) => records,
            ReadOutcome::Damaged { .. } => Vec::new(),
        })
        .flat_map(|record| match record {
            Record::Batch { events, .. } => events,
            _ => Vec::new(),
        })
        .filter_map(|event| match event {
            Event::Panic {
                message,
                location,
                backtrace,
                ..
            } => Some(Panic {
                message,
                location,
                backtrace,
            }),
            _ => None,
        })
        .last()
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or_default()
}

fn truncate(text: &str, chars: usize) -> String {
    match text.char_indices().nth(chars) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// RFC 3986: everything but the unreserved characters is escaped.
fn percent_encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() * 3);
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn issue_links_are_escaped_and_carry_the_panic() {
        let crash = Crash {
            report: PathBuf::from("/state/sismo/sendling-1-panic.sismo"),
            written_ns: 1,
            what: "a panic: boom & bust".to_owned(),
            panic: Some(Panic {
                message: "boom & bust".to_owned(),
                location: "src/state.rs:10:5".to_owned(),
                backtrace: "0: sendling::state::reduce".to_owned(),
            }),
        };
        let url = crash.issue_url();
        assert!(url.starts_with(&format!(
            "{NEW_ISSUE}?title=Crash%3A%20a%20panic%3A%20boom%20%26%20bust&body="
        )));
        assert!(url.contains("sendling%3A%3Astate%3A%3Areduce"));
        assert!(url.contains("sendling-1-panic.sismo"));
        assert!(!url.contains(' '));
    }

    #[test]
    fn truncation_keeps_whole_characters() {
        assert_eq!(truncate("señal", 3), "señ…");
        assert_eq!(truncate("ok", 3), "ok");
    }
}
