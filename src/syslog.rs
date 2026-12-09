// SPDX-License-Identifier: Apache-2.0
//! Built-in "syslog" page: shows the newest system log entry.
//!
//! A background thread tails a syslog file (default: auto-detect
//! `/var/log/syslog` or `/var/log/messages`, or an explicit path via
//! `--syslog` / the `syslog` config key).  The page always shows the
//! *latest* entry — skipped messages are not buffered or replayed — and
//! state updates are capped at 1 Hz, so the page update frequency is
//! coupled to new log events without busy rendering.
//!
//! Layout: line 1 carries the time and the unit's short name, the
//! remaining lines show the message word-wrapped (and truncated).

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::fonts::{self, Font};
use crate::log_debug;
use crate::render::{truncate, Display, Frame, Line};

/// Reserved built-in page name (selectable via `--page`/`--pages`).
pub const PAGE_NAME: &str = "syslog";

/// Poll interval of the tailer.
const POLL: Duration = Duration::from_millis(200);
/// Minimum time between two state updates (the 1 Hz page cap).
const COMMIT_MIN: Duration = Duration::from_secs(1);
/// Auto-detected log sources, in order.
const SOURCES: [&str; 2] = ["/var/log/syslog", "/var/log/messages"];

/// One parsed syslog entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// `HH:MM:SS` (empty when the line had no timestamp).
    pub time: String,
    /// Short name of the logging unit (tag without `[pid]`).
    pub unit: String,
    /// The message text.
    pub message: String,
}

/// Shared view of the newest entry for the render loop.
#[derive(Clone, Default)]
pub struct State {
    latest: Arc<Mutex<Option<Entry>>>,
}

impl State {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&self, entry: Entry) {
        *self.latest.lock().unwrap() = Some(entry);
    }

    /// The newest entry, if any.
    pub fn latest(&self) -> Option<Entry> {
        self.latest.lock().unwrap().clone()
    }
}

/// Spawn the tailer thread.  Returns immediately; without a usable log
/// source the thread logs a debug message and ends.
pub fn spawn(state: State, path: Option<String>) {
    std::thread::Builder::new()
        .name("kuksa-syslog".to_string())
        .spawn(move || tail(state, path))
        .expect("spawn kuksa-syslog thread");
}

/// Resolve the log file: the explicit path wins, otherwise the first
/// auto-detected source.
fn resolve_source(path: Option<String>) -> Option<PathBuf> {
    match path {
        Some(p) => Some(PathBuf::from(p)),
        None => SOURCES.iter().map(PathBuf::from).find(|p| p.is_file()),
    }
}

fn tail(state: State, path: Option<String>) {
    let Some(source) = resolve_source(path) else {
        log_debug!("syslog: no log file found (tried {})", SOURCES.join(", "));
        return;
    };
    // Show the newest line right away so the page is not empty at first.
    if let Ok(Some(entry)) = read_last_line(&source) {
        state.set(entry);
    }
    let mut offset = std::fs::metadata(&source).map(|m| m.len()).unwrap_or(0);
    let mut carry: Vec<u8> = Vec::new();
    let mut pending: Option<Entry> = None;
    // Old enough that the first event is committed immediately.
    let mut last_commit = Instant::now() - COMMIT_MIN;
    loop {
        std::thread::sleep(POLL);
        let mut file = match std::fs::File::open(&source) {
            Ok(f) => f,
            // Gone (rotation?) — try again next round.
            Err(_) => continue,
        };
        let len = match file.metadata() {
            Ok(m) => m.len(),
            Err(_) => continue,
        };
        if len < offset {
            // Truncated or rotated: start over.
            offset = 0;
            carry.clear();
        }
        let mut chunk = Vec::new();
        if len > offset
            && file.seek(SeekFrom::Start(offset)).is_ok()
            && file.read_to_end(&mut chunk).is_err()
        {
            continue;
        }
        offset = len;
        if !chunk.is_empty() {
            carry.extend_from_slice(&chunk);
            // Complete lines only; the remainder waits for more data.
            while let Some(pos) = carry.iter().position(|&b| b == b'\n') {
                let raw: Vec<u8> = carry.drain(..=pos).collect();
                let line = String::from_utf8_lossy(&raw[..raw.len() - 1]);
                let line = line.trim_end();
                if line.is_empty() {
                    continue;
                }
                pending = Some(parse(line).unwrap_or_else(|| fallback(line)));
            }
        }
        // Commit at most once per second — the newest pending entry
        // wins, skipped messages are dropped (never replayed).
        if pending.is_some() && last_commit.elapsed() >= COMMIT_MIN {
            state.set(pending.take().unwrap());
            last_commit = Instant::now();
        }
    }
}

/// The newest entry of the file, best effort (last complete line).
fn read_last_line(path: &Path) -> std::io::Result<Option<Entry>> {
    let mut file = std::fs::File::open(path)?;
    let len = file.metadata()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(8192)))?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf)?;
    let text = String::from_utf8_lossy(&buf);
    let mut lines = text.lines().rev().filter(|l| !l.trim().is_empty());
    // Without a trailing newline the last line may be half-written.
    let line = if buf.last() == Some(&b'\n') {
        lines.next()
    } else {
        lines.nth(1)
    };
    Ok(line.map(|l| parse(l).unwrap_or_else(|| fallback(l))))
}

/// Entry for a line that does not match the syslog format.
fn fallback(line: &str) -> Entry {
    Entry {
        time: String::new(),
        unit: String::new(),
        message: line.to_string(),
    }
}

/// Parse a classic syslog line: `Mon dd HH:MM:SS [host] tag[pid]: msg`.
/// Returns `None` for lines without a recognizable syslog header.
fn parse(line: &str) -> Option<Entry> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 4 || !is_time(fields[2]) {
        return None;
    }
    let time = fields[2].to_string();
    // Rest of the line with the *original* spacing (kernel-style
    // messages pad their sub-timestamps, e.g. `[   12.345]`).
    let rest = &line[skip_fields(line, 3)..];
    // The tag ends at `]:` (tag[pid]: msg) or at the first `: `
    // (plain `tag: msg`); everything after it is the message.
    let pos = rest.find("]:").or_else(|| rest.find(": "))?;
    let tag_part = &rest[..pos];
    let msg_part = &rest[pos + 2..];
    let tag = tag_part
        .split_whitespace()
        .next_back()?
        .split('[')
        .next()
        .unwrap_or_default()
        .to_string();
    let message = msg_part.trim().to_string();
    if message.is_empty() {
        return None;
    }
    Some(Entry {
        time,
        unit: tag,
        message,
    })
}

/// Byte offset of the start of field `n` (0-based) in `s`, skipping
/// over whitespace runs.
fn skip_fields(s: &str, n: usize) -> usize {
    let mut in_ws = false;
    let mut seen = 0;
    for (i, c) in s.char_indices() {
        if c.is_whitespace() {
            in_ws = true;
        } else if in_ws {
            in_ws = false;
            seen += 1;
            if seen == n {
                return i;
            }
        }
    }
    s.len()
}

fn is_time(s: &str) -> bool {
    let parts: Vec<&str> = s.split(':').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| p.len() == 2 && p.chars().all(|c| c.is_ascii_digit()))
        && parts[0].parse::<u8>().is_ok_and(|h| h < 24)
        && parts[1..]
            .iter()
            .all(|p| p.parse::<u8>().is_ok_and(|v| v < 60))
}

/// The syslog page frame: header line (time + unit) plus the wrapped
/// message in the remaining rows.
pub fn frame(state: &State, display: &Display, font: &Font) -> Frame {
    let max_w = (display.width as i32 - display.margin_left as i32).max(1);
    let rows = crate::render::text_rows(display, font);
    let Some(entry) = state.latest() else {
        return Frame::new(vec![Line::Full("syslog: no data".into())], None);
    };
    let header = truncate(&format!("{} {}", entry.time, entry.unit), max_w, font);
    let mut lines = vec![Line::Full(header)];
    let body_rows = rows.saturating_sub(1).max(1);
    for line in wrap(&entry.message, max_w, font)
        .into_iter()
        .take(body_rows)
    {
        lines.push(Line::Full(line));
    }
    Frame::new(lines, None)
}

/// Greedy word wrap at `max_w` pixels; single words wider than the
/// panel are truncated (the spec asks for wordwrap *and* truncation).
fn wrap(text: &str, max_w: i32, font: &Font) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let word = if fonts::text_width(word, font) > max_w {
            truncate(word, max_w, font)
        } else {
            word.to_string()
        };
        if cur.is_empty() {
            cur = word;
        } else if fonts::text_width(&format!("{} {}", cur, word), font) <= max_w {
            cur.push(' ');
            cur.push_str(&word);
        } else {
            lines.push(std::mem::take(&mut cur));
            cur = word;
        }
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::render;

    fn test_font() -> Font {
        Font::default_font().unwrap()
    }

    #[test]
    fn parse_classic_line_with_host() {
        let e = parse("Nov 15 14:23:01 racer systemd[1]: Started Foo Service.").unwrap();
        assert_eq!(e.time, "14:23:01");
        assert_eq!(e.unit, "systemd");
        assert_eq!(e.message, "Started Foo Service.");
    }

    #[test]
    fn parse_line_without_host() {
        let e = parse("Nov 15 14:23:01 sshd[221]: Connection closed").unwrap();
        assert_eq!(e.time, "14:23:01");
        assert_eq!(e.unit, "sshd");
        assert_eq!(e.message, "Connection closed");
    }

    #[test]
    fn parse_kernel_style_line() {
        let e = parse("Nov 15 14:23:01 racer kernel: [   12.345] usb 1-1: new device").unwrap();
        assert_eq!(e.unit, "kernel");
        assert_eq!(e.message, "[   12.345] usb 1-1: new device");
    }

    #[test]
    fn parse_garbage_yields_none() {
        assert!(parse("not a syslog line").is_none());
        assert!(parse("Nov 15 99:99:99 tag: msg").is_none()); // invalid time
        assert!(parse("Nov 15 14:23:01 tag:").is_none()); // no message
    }

    #[test]
    fn fallback_keeps_whole_line() {
        let e = fallback("some random line");
        assert_eq!(e.message, "some random line");
        assert_eq!(e.time, "");
    }

    #[test]
    fn read_last_line_from_file() {
        let dir = std::env::temp_dir().join("kuksa-oled-syslog-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("syslog");
        std::fs::write(
            &path,
            "Nov 15 14:00:00 host a[1]: first\nNov 15 14:01:00 host b[2]: second\n",
        )
        .unwrap();
        let e = read_last_line(&path).unwrap().unwrap();
        assert_eq!(e.unit, "b");
        assert_eq!(e.message, "second");
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn wrap_splits_at_width_and_truncates_long_words() {
        let font = test_font();
        let width = fonts::text_width("AAAAAAAA AAAAAAAA", &font); // 2 words
        let lines = wrap("AAAAAAAA AAAAAAAA BBBB", width, &font);
        assert_eq!(lines.len(), 2);
        assert!(fonts::text_width(&lines[0], &font) <= width);
        // One oversized word is truncated, not split mid-word forever.
        let long = "x".repeat(200);
        let lines = wrap(&long, width, &font);
        assert_eq!(lines.len(), 1);
        assert!(fonts::text_width(&lines[0], &font) <= width);
        assert!(lines[0].ends_with(".."));
    }

    #[test]
    fn frame_without_entry() {
        let state = State::new();
        let f = frame(&state, &Display::default(), &test_font());
        match &f.lines[0] {
            Line::Full(t) => assert_eq!(t, "syslog: no data"),
            other => panic!("expected full line, got {:?}", other),
        }
    }

    #[test]
    fn frame_with_entry_renders() {
        let state = State::new();
        state.set(Entry {
            time: "14:23:01".into(),
            unit: "systemd".into(),
            message: "Started Foo Service.".into(),
        });
        let f = frame(&state, &Display::default(), &test_font());
        assert!(f.lines.len() >= 2);
        match &f.lines[0] {
            Line::Full(t) => {
                assert!(t.contains("14:23:01"), "{t}");
                assert!(t.contains("systemd"), "{t}");
            }
            other => panic!("expected full line, got {:?}", other),
        }
        // The frame renders within the panel.
        let fb = render(&f, &Display::default(), &test_font());
        assert_eq!(fb.bytes.len(), 128 * 32 / 8);
    }

    #[test]
    fn tailer_picks_up_new_lines() {
        let dir = std::env::temp_dir().join("kuksa-oled-syslog-tail");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("syslog");
        std::fs::write(&path, "Nov 15 14:00:00 host a[1]: first\n").unwrap();
        let state = State::new();
        spawn(state.clone(), Some(path.to_string_lossy().to_string()));
        // The initial content shows up right away.
        let mut waited = 0;
        while state.latest().is_none() && waited < 100 {
            std::thread::sleep(Duration::from_millis(10));
            waited += 10;
        }
        assert!(state.latest().is_some(), "initial line must show up");
        // A new line is committed within the 1 Hz cap.
        std::fs::write(
            &path,
            "Nov 15 14:00:00 host a[1]: first\nNov 15 14:01:00 host c[3]: newer\n",
        )
        .unwrap();
        let mut waited = 0;
        while state.latest().as_ref().map(|e| e.message.clone()) != Some("newer".to_string())
            && waited < 3000
        {
            std::thread::sleep(Duration::from_millis(50));
            waited += 50;
        }
        let e = state.latest().expect("entry");
        assert_eq!(e.message, "newer");
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }
}
