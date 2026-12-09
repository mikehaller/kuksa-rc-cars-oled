// SPDX-License-Identifier: Apache-2.0
//! Display page definitions.
//!
//! Pages are templates with `${...}` variables (see `template.rs` and
//! `docs/user-guide.md`).  They are read from `pages.yaml` in the
//! working directory; when that file is absent, built-in default pages
//! are used.  No VSS paths are hard-coded in the Rust code — the pages
//! (and therefore the set of signals to watch) come from configuration.

use std::collections::HashMap;
use std::fs;

use serde::Deserialize;

use crate::broker;
use crate::render::{Frame, Line, StatusIcon};
use crate::template::{self, Builtins, Context};

/// Default Kuksa Databroker endpoint.
pub const DEFAULT_BROKER: &str = "http://127.0.0.1:55555";

/// Page configuration file name (loaded from the working directory).
pub const PAGES_FILE: &str = "pages.yaml";

/// Built-in default pages, used when no `pages.yaml` exists.  They only
/// reference built-in variables and signals the RC-car provider
/// publishes; user layouts live in `pages.yaml`.
const DEFAULT_PAGES: [(&str, &str); 2] = [
    (
        "kuksa",
        "${broker.name%Kuksa: connecting...} ${broker.version}\n\
         ${signals} VSS Signals ${actors} Actors\n\
         VSS Updates                      ${rate}/s",
    ),
    (
        "system",
        "BAT  ${Vehicle.LowVoltageBattery.CurrentVoltage:.1f%--} V\n\
         CUR  ${Vehicle.LowVoltageBattery.CurrentCurrent:.2f%--} A\n\
         PWR  ${Vehicle.LowVoltageBattery.CurrentPower:.0f%--} W",
    ),
];

/// `pages.yaml` structure.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PagesFile {
    /// Static name/value pairs usable as `${name}`.
    #[serde(default)]
    parameter: HashMap<String, String>,
    /// Shortcuts: name → template body usable as `${name}`.
    #[serde(default)]
    aliases: HashMap<String, String>,
    /// Page name → template (multi-line).
    pages: HashMap<String, String>,
}

/// The loaded page configuration: parameters, aliases and the pages
/// themselves (rotation order = alphabetical by name).
pub struct PageSet {
    parameters: HashMap<String, String>,
    aliases: HashMap<String, String>,
    names: Vec<String>,
    templates: HashMap<String, String>,
}

impl PageSet {
    /// Load `pages.yaml` from the working directory; fall back to the
    /// built-in defaults when the file is absent.  Malformed files are
    /// a hard error.
    pub fn load() -> Result<PageSet, String> {
        match fs::read_to_string(PAGES_FILE) {
            Ok(text) => {
                let file: PagesFile =
                    serde_yaml_ng::from_str(&text).map_err(|e| format!("{}: {}", PAGES_FILE, e))?;
                if file.pages.is_empty() {
                    return Err(format!("{}: no pages defined", PAGES_FILE));
                }
                let mut names: Vec<String> = file.pages.keys().cloned().collect();
                names.sort();
                Ok(PageSet {
                    parameters: file.parameter,
                    aliases: file.aliases,
                    names,
                    templates: file.pages,
                })
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PageSet::default_pages()),
            Err(e) => Err(format!("{}: {}", PAGES_FILE, e)),
        }
    }

    fn default_pages() -> PageSet {
        PageSet {
            parameters: HashMap::new(),
            aliases: HashMap::new(),
            names: DEFAULT_PAGES.iter().map(|(n, _)| n.to_string()).collect(),
            templates: DEFAULT_PAGES
                .iter()
                .map(|(n, t)| (n.to_string(), t.to_string()))
                .collect(),
        }
    }

    /// Page names in rotation order.
    pub fn names(&self) -> &[String] {
        &self.names
    }

    /// True when `name` is a configured page.
    pub fn has(&self, name: &str) -> bool {
        self.templates.contains_key(name)
    }

    /// The VSS paths referenced by all templates — the signals to keep
    /// values for (built-ins, parameters and aliases are skipped).
    pub fn watched_paths(&self) -> Vec<String> {
        let mut paths = Vec::new();
        for template in self.templates.values() {
            for key in crate::template::keys(template) {
                let base = key.strip_suffix("[unit]").unwrap_or(key.as_str());
                // VSS paths start with an uppercase root segment.
                if !base.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    || crate::template::is_builtin(base)
                    || self.parameters.contains_key(base)
                    || self.aliases.contains_key(base)
                {
                    continue;
                }
                if !paths.iter().any(|p| p == base) {
                    paths.push(base.to_string());
                }
            }
        }
        paths.sort();
        paths
    }

    fn context<'a>(&'a self, state: &'a broker::State, rate: u64) -> Context<'a> {
        let builtins = Builtins {
            broker_name: state.server_name.clone().unwrap_or_default(),
            broker_version: state.server_version.clone().unwrap_or_default(),
            signals: state.signals,
            actors: state.actors,
            rate,
            connected: state.connected,
        };
        Context {
            parameters: &self.parameters,
            aliases: &self.aliases,
            builtins,
            state,
        }
    }
}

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
                .map(|line| Line::Full(template::render(line, &ctx)))
                .collect()
        }
        None => Vec::new(),
    };
    Frame::new(lines, icon)
}

impl PageSet {
    fn template_text(&self, name: &str) -> Option<&str> {
        self.templates.get(name).map(|s| s.as_str())
    }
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
    fn watched_paths_exclude_builtins_and_aliases() {
        // A page set with only one custom template: built-ins, the
        // parameter/alias name and a non-VSS-looking key are skipped,
        // the VSS path (including its [unit] accessor) is kept.
        let pages = PageSet {
            parameters: HashMap::new(),
            aliases: HashMap::new(),
            names: vec!["custom".to_string()],
            templates: HashMap::from([(
                "custom".to_string(),
                "${broker.name} ${Vehicle.Speed[unit]} ${name}\n${.Speed}%x".to_string(),
            )]),
        };
        assert_eq!(pages.watched_paths(), vec!["Vehicle.Speed".to_string()]);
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
    fn system_page_truncation_helper_unaffected() {
        // text_width is still used by nothing in pages anymore but is
        // part of the public API; keep a smoke test for it.
        let font = test_font();
        assert!(crate::fonts::text_width("hello", &font) > 0);
    }
}
