// SPDX-License-Identifier: Apache-2.0
//! Display page definitions.
//!
//! Pages are templates with `${...}` variables (see [`variables`] and
//! `docs/user-guide.md`).  They are read from `pages.yaml` in the
//! working directory; when that file is absent, built-in default pages
//! are used.  No VSS paths are hard-coded in the Rust code — the pages
//! (and therefore the set of signals to watch) come from configuration.

pub mod builtin;
pub mod userdefined;
pub mod variables;

pub use builtin::DEFAULT_BROKER;
pub use userdefined::{PageSet, PAGES_FILE};

use crate::broker;
use crate::render::{Frame, Line, StatusIcon};

/// Assemble the frame for page `name` from a broker-state snapshot.
/// `blink` controls the status icon (shown every other frame).
pub fn frame(name: &str, state: &broker::State, rate: u64, blink: bool, pages: &PageSet) -> Frame {
    let icon = if blink {
        Some(if state.connected {
            StatusIcon::Check
        } else {
            StatusIcon::Warning
        })
    } else {
        None
    };
    let lines = match pages.template_text(name) {
        Some(template) => {
            let ctx = pages.context(state, rate);
            template
                .lines()
                .map(|line| Line::Full(variables::render(line, &ctx)))
                .collect()
        }
        None => Vec::new(),
    };
    Frame::new(lines, icon)
}

/// Build a frame from static text lines (`once --text`).  Real newlines
/// and the two-character escape `\n` separate lines; lines beyond the
/// panel's row count are ignored at render time.
pub fn text_frame(text: &str) -> Frame {
    Frame::new(
        text.replace("\\n", "\n")
            .lines()
            .map(|l| Line::Full(l.to_string()))
            .collect(),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fonts::Font;
    use crate::render::{render, Display};

    fn test_font() -> Font {
        Font::default_font().unwrap()
    }

    fn state_with(values: &[(&str, &str)]) -> broker::State {
        let bs = broker::BrokerState::new();
        bs.set_connected(true);
        bs.set_server("databroker", "0.7.2");
        bs.set_counts(273, 6);
        for (path, value) in values {
            bs.record_value(path, (*value).to_string());
        }
        bs.set_catalog(&[
            "Vehicle.Speed".to_string(),
            "Vehicle.LowVoltageBattery.CurrentVoltage".to_string(),
        ]);
        bs.snapshot()
    }

    #[test]
    fn default_pages_render() {
        let pages = PageSet::default_pages();
        let state = state_with(&[]);
        let f = frame("kuksa", &state, 302, true, &pages);
        assert_eq!(f.icon, Some(StatusIcon::Check));
        assert_eq!(f.lines.len(), 3);
        match &f.lines[0] {
            Line::Full(t) => assert!(t.contains("databroker 0.7.2"), "{t}"),
            other => panic!("expected full line, got {:?}", other),
        }
        match &f.lines[1] {
            Line::Full(t) => assert_eq!(t, "273 VSS Signals 6 Actors"),
            other => panic!("expected full line, got {:?}", other),
        }
        match &f.lines[2] {
            Line::Full(t) => assert!(t.ends_with("302/s"), "{t}"),
            other => panic!("expected full line, got {:?}", other),
        }
    }

    #[test]
    fn default_system_page_missing_values_use_default() {
        let pages = PageSet::default_pages();
        let state = state_with(&[]);
        let f = frame("system", &state, 0, false, &pages);
        assert_eq!(f.lines.len(), 3);
        match &f.lines[0] {
            Line::Full(t) => assert_eq!(t, "BAT  -- V"),
            other => panic!("expected full line, got {:?}", other),
        }
    }

    #[test]
    fn disconnected_page() {
        let pages = PageSet::default_pages();
        let state = broker::BrokerState::new().snapshot();
        let f = frame("kuksa", &state, 0, true, &pages);
        assert_eq!(f.icon, Some(StatusIcon::Warning));
        match &f.lines[0] {
            Line::Full(t) => assert!(t.contains("Kuksa: connecting..."), "{t}"),
            other => panic!("expected full line, got {:?}", other),
        }
    }

    #[test]
    fn icon_blinking_toggles() {
        let pages = PageSet::default_pages();
        let state = state_with(&[]);
        assert!(frame("kuksa", &state, 0, true, &pages).icon.is_some());
        assert!(frame("kuksa", &state, 0, false, &pages).icon.is_none());
    }

    #[test]
    fn text_frame_lines() {
        let f = text_frame("one\ntwo");
        assert_eq!(f.lines.len(), 2);
        match &f.lines[0] {
            Line::Full(t) => assert_eq!(t, "one"),
            other => panic!("expected full line, got {:?}", other),
        }
        // The two-character escape \n separates lines as well.
        let f = text_frame("one\\ntwo");
        assert_eq!(f.lines.len(), 2);
        // More lines than the panel has rows: render() ignores the extras.
        let f = text_frame("a\nb\nc\nd\ne\nf");
        let fb = render(&f, &Display::default(), &test_font());
        assert_eq!(fb.bytes.len(), 128 * 32 / 8);
    }

    #[test]
    fn render_smoke() {
        let pages = PageSet::default_pages();
        let state = state_with(&[("Vehicle.Speed", "50")]);
        for name in pages.names() {
            let fb = render(
                &frame(name, &state, 10, true, &pages),
                &Display::default(),
                &test_font(),
            );
            assert!(fb.bytes.iter().any(|&b| b != 0));
        }
    }

    #[test]
    fn text_width_smoke() {
        // text_width is part of the public font API; keep a smoke test.
        let font = test_font();
        assert!(crate::fonts::text_width("hello", &font) > 0);
    }
}
