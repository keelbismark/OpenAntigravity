//! Relay log directory, version marker, repeat collapsing, and atomic line logging.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::resolvers::Verdict;

use super::{RELAY_VERSION, VERSION_FILE};

const LOG_LIMIT_BYTES: u64 = 64 * 1024;
/// How long a line has to repeat within to be counted rather than written.
const REPEAT_WINDOW: Duration = Duration::from_secs(30);
/// …and how many repeats are counted before the tally is written anyway, so a
/// problem repeating forever is never silent.
pub(super) const REPEAT_RUN: u32 = 50;

/// Log prefix for what the answer turned out to be. `substituted` is the only
/// one that means the region gate is actually being defeated for that name;
/// `PASSTHROUGH` shouts because it is the failure the old `ok` used to hide.
pub(super) fn verdict_tag(v: Verdict) -> &'static str {
    match v {
        Verdict::Substituted => "substituted",
        Verdict::Sibling => "sibling",
        Verdict::Passthrough => "PASSTHROUGH",
        Verdict::Unknown => "ok",
    }
}

/// Log and relay state directory: `data/` next to the exe in portable mode,
/// otherwise the OS user data dir so an unelevated relay can always write.
pub fn log_dir() -> PathBuf {
    if let Some(dir) = crate::portable::data_dir() {
        return dir;
    }
    crate::portable::system_data_dir()
}

pub fn log_path() -> PathBuf {
    log_dir().join("forwarder.log")
}

pub fn version_path() -> PathBuf {
    log_dir().join(VERSION_FILE)
}

/// Records which relay generation is in place. Called both by the installer and
/// by the relay itself at startup: the installer's write is what makes the
/// answer correct the moment an upgrade finishes, and the relay's write is what
/// keeps it honest if the exe ever gets there some other way.
pub fn record_version() {
    if let Some(dir) = version_path().parent() {
        fs::create_dir_all(dir).ok();
    }
    fs::write(version_path(), RELAY_VERSION.to_string()).ok();
}

/// The relay generation currently installed. `0` for a relay old enough not to
/// have written one - which is exactly the case worth reporting.
pub fn installed_version() -> u32 {
    parse_version(fs::read_to_string(version_path()).ok().as_deref())
}

/// Anything unreadable counts as the oldest possible relay: the file is written
/// by us and never edited, so a value that will not parse means something else
/// wrote it, and "reinstall" is the right answer to that too.
pub(super) fn parse_version(raw: Option<&str>) -> u32 {
    raw.and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

/// Local wall-clock `HH:MM:SS` for a log line.
///
/// Local, not UTC: the only reader is a user comparing the log against the moment
/// their editor showed an error, and asking them to do timezone arithmetic on a
/// bug report is how a report becomes useless. Empty where there is no local
/// clock to read (`utils::local_clock`), which costs a stamp rather than a line.
fn stamp() -> String {
    crate::utils::local_clock().map_or_else(String::new, |c| c.hms())
}

/// Best-effort logging: a background process with no console is otherwise
/// impossible to diagnose. Truncated rather than rotated - nothing here is
/// worth keeping across sessions.
///
/// Every line is stamped. Without it a log says what happened but never *when*,
/// so a torn connection cannot be lined up against the error the user saw - which
/// is precisely the question a bug report asks.
pub(super) fn log(line: &str) {
    // Never from a test. The file is the *installed* relay's log, and a unit test
    // exercising `health` or `routes` used to append lines like «тест отложен на
    // 5 мин» to it on the developer's machine - which the window's «Сохранить
    // отчёт» now puts in a support file (G18's other half).
    if cfg!(test) {
        return;
    }
    let (note, write_line) = collapse_repeat(line);
    if note.is_none() && !write_line {
        return;
    }
    let path = log_path();
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).ok();
    }
    let _ = crate::utils::rotate_log_file(&path, LOG_LIMIT_BYTES);
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
        // One write per line. `writeln!` with arguments issues a write per
        // piece, and an append is atomic only per write, so two threads (or two
        // processes) logging at once interleaved into lines like
        // «16:48:2616:48:26 PASSTHROUGH … PASSTHROUGH …» - seen in reports from
        // both platforms.
        let at = stamp();
        let mut entry = String::new();
        if let Some(note) = note {
            entry.push_str(&format!("{} {}\n", at, note));
        }
        if write_line {
            entry.push_str(&format!("{} {}\n", at, line));
        }
        f.write_all(entry.as_bytes()).ok();
    }
}

/// Collapses a run of one identical line into a count.
///
/// The log holds 64 KB and the report shows its last 60 lines, so a burst of
/// one message costs exactly the minutes a report is about: a field report
/// (2026-09-21) spent fifteen of its sixty visible lines on the same
/// «напрямую …: имя не разрешается» inside a single second, and the route
/// switch that followed was off the top of it.
///
/// Returns the tally line to write first, if any, and whether `line` itself is
/// written. The *first* of a run always goes out at once - the news is that it
/// happened, and a delayed first line is a log that lies about when.
type RepeatState = (String, u32, Instant);

pub(super) fn collapse_repeat(line: &str) -> (Option<String>, bool) {
    static RUN: Mutex<Option<RepeatState>> = Mutex::new(None);
    let tally = |n: u32| format!("↑ то же самое ещё {} раз", n);
    let Ok(mut g) = RUN.lock() else {
        return (None, true);
    };
    let same = g
        .as_ref()
        .is_some_and(|(prev, _, at)| prev == line && at.elapsed() < REPEAT_WINDOW);
    if same {
        let mut flush = None;
        if let Some((_, n, at)) = g.as_mut() {
            *n += 1;
            *at = Instant::now();
            if *n >= REPEAT_RUN {
                flush = Some(tally(*n));
                *n = 0;
            }
        }
        return (flush, false);
    }
    let held = g.as_ref().map_or(0, |(_, n, _)| *n);
    *g = Some((line.to_string(), 0, Instant::now()));
    ((held > 0).then(|| tally(held)), true)
}

/// The only way a failed start can be reported: the console is gone by then.
pub fn log_fatal(message: &str) {
    log(&format!("fatal: {}", message));
}

/// The proxy shares the relay's log - it runs in the same process, and one file
/// is what makes a resolve and the connection that followed it readable together.
pub fn log_proxy(message: &str) {
    log(&format!("proxy        {}", message));
}

/// Who answered a race that produced no substitution, and whether a reference
/// was available to judge it. Only logged on that path: it is the one where the
/// interesting question is which provider was missing, and it is rare enough
/// that a line per occurrence is affordable.
pub fn log_race(name: &str, heard: &[&str], had_reference: bool) {
    log(&format!(
        "race         {} heard [{}]{}",
        name,
        heard.join(", "),
        if had_reference { "" } else { " (no reference)" }
    ));
}
