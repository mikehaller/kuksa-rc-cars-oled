// SPDX-License-Identifier: Apache-2.0
//! User-defined pages: the `pages.yaml` file and the [`PageSet`] it
//! produces (parameters, aliases and page templates).
//!
//! When the file is absent the built-in defaults from [`super::builtin`]
//! are used; a malformed file is a hard error.

use std::collections::HashMap;
use std::fs;

use serde::Deserialize;

use super::builtin::DEFAULT_PAGES;
use super::variables::{self, Builtins, Context};
use crate::broker;

/// Page configuration file name (loaded from the working directory).
pub const PAGES_FILE: &str = "pages.yaml";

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

    pub(crate) fn default_pages() -> PageSet {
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
            for key in variables::keys(template) {
                let base = key.strip_suffix("[unit]").unwrap_or(key.as_str());
                // VSS paths start with an uppercase root segment.
                if !base.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    || variables::is_builtin(base)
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

    pub(crate) fn context<'a>(&'a self, state: &'a broker::State, rate: u64) -> Context<'a> {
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

    pub(crate) fn template_text(&self, name: &str) -> Option<&str> {
        self.templates.get(name).map(|s| s.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
