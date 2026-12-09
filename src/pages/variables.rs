// SPDX-License-Identifier: Apache-2.0
//! Page template variables: resolution of the `${...}` macros.
//!
//! Page content is described with `${...}` variables that are resolved
//! at render time (see `docs/user-guide.md`):
//!
//! * `${name}` — parameter, alias or built-in variable
//! * `${Vehicle.Speed}` — current value of a VSS signal
//! * `${Vehicle.Speed[unit]}` — the signal's unit from the catalog
//! * `${name:.2f}` — numeric formatting of the resolved value
//! * `${name:.2f%n/a}` — default value when nothing is available
//! * `\$` / `\\` — escaped dollar sign / backslash
//!
//! Unavailable values render as blank; paths missing from the VSS
//! catalog render as `!ERR` (unless a default is given).

use std::collections::HashMap;

use crate::broker;

/// Built-in variables available in every template.
#[derive(Debug, Clone, Default)]
pub struct Builtins {
    pub broker_name: String,
    pub broker_version: String,
    pub signals: usize,
    pub actors: usize,
    pub rate: u64,
    pub connected: bool,
}

/// Everything a template can reference.
pub struct Context<'a> {
    pub parameters: &'a HashMap<String, String>,
    pub aliases: &'a HashMap<String, String>,
    /// Built-in variables (taken by value: they depend on the state).
    pub builtins: Builtins,
    pub state: &'a broker::State,
}

/// Render `template` with the values from `ctx`.
pub fn render(template: &str, ctx: &Context) -> String {
    let chars: Vec<char> = template.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' if i + 1 < chars.len() => {
                // Escapes: \$ -> $ and \\ -> \; a backslash before
                // anything else stays a literal backslash.
                match chars[i + 1] {
                    '$' | '\\' => {
                        out.push(chars[i + 1]);
                        i += 2;
                    }
                    _ => {
                        out.push('\\');
                        i += 1;
                    }
                }
            }
            '$' if i + 1 < chars.len() && chars[i + 1] == '{' => {
                // Find the closing '}' (a `\}` is an escaped brace inside
                // the default value).
                let mut j = i + 2;
                let mut found = None;
                while j < chars.len() {
                    match chars[j] {
                        '\\' => j += 1, // skip the escaped char
                        '}' => {
                            found = Some(j);
                            break;
                        }
                        _ => {}
                    }
                    j += 1;
                }
                let body_end = match found {
                    Some(e) => e,
                    None => {
                        // Unterminated: render literally.
                        out.push('$');
                        i += 1;
                        continue;
                    }
                };
                let body: String = chars[i + 2..body_end].iter().collect();
                out.push_str(&resolve(&body, ctx));
                i = body_end + 1;
            }
            other => {
                out.push(other);
                i += 1;
            }
        }
    }
    out
}

/// Resolve one `${body}` expression.  Structure: `key[:fmt[%default]]`
/// — the default may contain `:` and escaped `\}`.
fn resolve(body: &str, ctx: &Context) -> String {
    // Split off the default first (it may contain ':'), then the format.
    let (before_pct, default) = split_once_outside(body, '%');
    let (key_part, format) = split_once_outside(before_pct, ':');
    let default = default.map(unescape);
    let key = key_part.trim();
    let format = format.filter(|f| !f.is_empty());
    if key.is_empty() {
        return ERR.to_string();
    }

    let raw: Option<String> = match raw_value(key, ctx) {
        Value::Found(v) => Some(v),
        Value::Missing => None,
        Value::Unknown => {
            return default.unwrap_or_else(|| ERR.to_string());
        }
    };

    match raw {
        Some(v) => match &format {
            None => v,
            Some(fmt) => match format_number(&v, fmt) {
                Some(s) => s,
                None => ERR.to_string(),
            },
        },
        None => default.unwrap_or_else(String::new),
    }
}

/// Resolution outcome of a variable key.
enum Value {
    Found(String),
    /// Known but no value yet (or offline): renders blank.
    Missing,
    /// Not in the VSS catalog: renders `!ERR` unless a default exists.
    Unknown,
}

fn raw_value(key: &str, ctx: &Context) -> Value {
    // Unit accessor: `${path[unit]}`.
    if let Some(base) = key.strip_suffix("[unit]") {
        if !ctx.state.connected {
            return Value::Missing;
        }
        if !ctx.state.has_path(base) {
            return Value::Unknown;
        }
        return match ctx.state.unit(base) {
            Some(u) => Value::Found(u.to_string()),
            None => Value::Missing,
        };
    }
    // Built-ins (empty values count as missing, so defaults apply).
    if is_builtin(key) {
        return match builtin(key, &ctx.builtins) {
            Some(b) if !b.is_empty() => Value::Found(b),
            _ => Value::Missing,
        };
    }
    // Parameters and aliases.
    if let Some(v) = ctx.parameters.get(key) {
        return Value::Found(v.clone());
    }
    if let Some(alias) = ctx.aliases.get(key) {
        return Value::Found(render(alias, ctx));
    }
    // VSS path.
    if !ctx.state.connected {
        return Value::Missing;
    }
    if !ctx.state.has_path(key) {
        return Value::Unknown;
    }
    match ctx.state.value(key) {
        Some(v) => Value::Found(v.to_string()),
        None => Value::Missing,
    }
}

fn builtin(key: &str, b: &Builtins) -> Option<String> {
    Some(match key {
        "broker.name" => b.broker_name.clone(),
        "broker.version" => b.broker_version.clone(),
        "signals" => b.signals.to_string(),
        "actors" => b.actors.to_string(),
        "rate" => b.rate.to_string(),
        "connected" => b.connected.to_string(),
        _ => return None,
    })
}

/// True for built-in variable names.
pub fn is_builtin(key: &str) -> bool {
    matches!(
        key,
        "broker.name" | "broker.version" | "signals" | "actors" | "rate" | "connected"
    )
}

/// All `${...}` keys referenced in `template` (in order, duplicates
/// included).  Used to derive the set of signals to watch.
pub fn keys(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && i + 1 < chars.len() && chars[i + 1] == '{' {
            let mut j = i + 2;
            let mut found = None;
            while j < chars.len() {
                match chars[j] {
                    '\\' => j += 1,
                    '}' => {
                        found = Some(j);
                        break;
                    }
                    _ => {}
                }
                j += 1;
            }
            if let Some(end) = found {
                let body: String = chars[i + 2..end].iter().collect();
                let (before_pct, _) = split_once_outside(&body, '%');
                let (key_part, _) = split_once_outside(before_pct, ':');
                let key = key_part.trim().to_string();
                if !key.is_empty() {
                    out.push(key);
                }
                i = end + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// `!ERR` marker for variables that cannot be resolved.
const ERR: &str = "!ERR";

/// Split at the first `sep` that is not escaped with a backslash.
fn split_once_outside(s: &str, sep: char) -> (&str, Option<&str>) {
    let bytes = s.as_bytes();
    let mut escaped = false;
    for (i, &c) in bytes.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            b'\\' => escaped = true,
            b if b as char == sep => return (&s[..i], Some(&s[i + 1..])),
            _ => {}
        }
    }
    (s, None)
}

/// Turn `\}` back into `}` (the only escape inside default values).
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Format `value` (a numeric string) with a Rust-like format spec such
/// as `.2f`, `+.2f`, `06.2f` or `3f`.  Returns `None` when the value is
/// not numeric or the spec is unsupported.
fn format_number(value: &str, spec: &str) -> Option<String> {
    let v: f64 = value.trim().parse().ok()?;
    let mut rest = spec;
    let mut sign_forced = false;
    if let Some(r) = rest.strip_prefix('+') {
        sign_forced = true;
        rest = r;
    }
    let mut zero_pad = false;
    if let Some(r) = rest.strip_prefix('0') {
        zero_pad = true;
        rest = r;
    }
    let mut width = 0usize;
    let mut digits = String::new();
    let mut precision: Option<usize> = None;
    let mut kind = 'f';
    let bytes: Vec<char> = rest.chars().collect();
    let mut i = 0;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        digits.push(bytes[i]);
        i += 1;
    }
    if !digits.is_empty() {
        width = digits.parse().ok()?;
    }
    if i < bytes.len() && bytes[i] == '.' {
        i += 1;
        let mut pd = String::new();
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            pd.push(bytes[i]);
            i += 1;
        }
        precision = Some(pd.parse().ok()?);
    }
    if i < bytes.len() {
        kind = bytes[i];
        i += 1;
    }
    if i != bytes.len() {
        return None; // trailing junk
    }
    if kind != 'f' {
        return None; // only float formatting is supported
    }
    let precision = precision.unwrap_or(2);
    let mut body = format!("{:.*}", precision, v);
    if sign_forced && !body.starts_with('-') {
        body.insert(0, '+');
    }
    if zero_pad && body.len() < width {
        let (sign, digits) = body.split_once(['-', '+']).unwrap_or(("", body.as_str()));
        body = format!(
            "{sign}{0:0>width$}",
            digits,
            width = width - usize::from(!sign.is_empty())
        );
    } else if body.len() < width {
        body = format!("{:>width$}", body, width = width);
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> &'static HashMap<String, String> {
        static EMPTY: std::sync::OnceLock<HashMap<String, String>> = std::sync::OnceLock::new();
        EMPTY.get_or_init(HashMap::new)
    }

    fn ctx<'a>(state: &'a broker::State, b: &'a Builtins) -> Context<'a> {
        Context {
            parameters: empty(),
            aliases: empty(),
            builtins: b.clone(),
            state,
        }
    }

    fn state() -> broker::State {
        let bs = broker::BrokerState::new();
        bs.set_connected(true);
        bs.record_value("Vehicle.Speed", "50".to_string());
        bs.record_value("Vehicle.Temp", "21.456".to_string());
        bs.set_catalog(&[
            "Vehicle.Speed".to_string(),
            "Vehicle.Temp".to_string(),
            "Vehicle.Missing".to_string(),
        ]);
        bs.set_units(&[("Vehicle.Speed".to_string(), "km/h".to_string())]);
        bs.snapshot()
    }

    fn builtins() -> Builtins {
        Builtins {
            broker_name: "databroker".into(),
            broker_version: "0.7.2".into(),
            signals: 273,
            actors: 6,
            rate: 302,
            connected: true,
        }
    }

    #[test]
    fn plain_text_unchanged() {
        let s = state();
        let b = builtins();
        assert_eq!(render("hello\nworld", &ctx(&s, &b)), "hello\nworld");
    }

    #[test]
    fn builtin_and_path_values() {
        let s = state();
        let b = builtins();
        assert_eq!(
            render("${broker.name} ${broker.version}", &ctx(&s, &b)),
            "databroker 0.7.2"
        );
        assert_eq!(render("${rate}/s", &ctx(&s, &b)), "302/s");
        assert_eq!(render("${Vehicle.Speed}", &ctx(&s, &b)), "50");
    }

    #[test]
    fn unit_accessor() {
        let s = state();
        let b = builtins();
        assert_eq!(render("${Vehicle.Speed[unit]}", &ctx(&s, &b)), "km/h");
    }

    #[test]
    fn formatting() {
        let s = state();
        let b = builtins();
        assert_eq!(render("${Vehicle.Temp:.1f}", &ctx(&s, &b)), "21.5");
        assert_eq!(render("${Vehicle.Temp:+.2f}", &ctx(&s, &b)), "+21.46");
        assert_eq!(render("${Vehicle.Temp:06.2f}", &ctx(&s, &b)), "021.46");
        assert_eq!(render("${Vehicle.Speed:3f}", &ctx(&s, &b)), "50.00");
    }

    #[test]
    fn defaults_and_errors() {
        let s = state();
        let b = builtins();
        // Known path, no value yet -> blank.
        assert_eq!(render("[${Vehicle.SpeedX}]", &ctx(&s, &b)), "[!ERR]");
        // Not in catalog -> !ERR.
        assert_eq!(render("${Vehicle.Nope}", &ctx(&s, &b)), "!ERR");
        // Default used when missing.
        assert_eq!(render("${Vehicle.Nope:.2f%n/a}", &ctx(&s, &b)), "n/a");
        // Missing value (known, no datapoint) with default.
        let bs = broker::BrokerState::new();
        bs.set_connected(true);
        bs.set_catalog(&["Vehicle.Later".to_string()]);
        let s2 = bs.snapshot();
        assert_eq!(render("${Vehicle.Later%later}", &ctx(&s2, &b)), "later");
        assert_eq!(render("${Vehicle.Later}", &ctx(&s2, &b)), "");
    }

    #[test]
    fn offline_renders_blank() {
        let bs = broker::BrokerState::new();
        let s = bs.snapshot();
        let b = Builtins::default();
        assert_eq!(render("[${Vehicle.Speed}]", &ctx(&s, &b)), "[]");
    }

    #[test]
    fn parameters_and_aliases() {
        let s = state();
        let b = builtins();
        let mut params = HashMap::new();
        params.insert("name".to_string(), "John".to_string());
        let mut aliases = HashMap::new();
        aliases.insert("temp".to_string(), "${Vehicle.Temp:.1f}".to_string());
        let c = Context {
            parameters: &params,
            aliases: &aliases,
            builtins: b.clone(),
            state: &s,
        };
        assert_eq!(render("Hello ${name}!", &c), "Hello John!");
        assert_eq!(render("T=${temp}", &c), "T=21.5");
    }

    #[test]
    fn escapes() {
        let s = state();
        let b = builtins();
        assert_eq!(render("100 \\$ ${rate}", &ctx(&s, &b)), "100 $ 302");
        assert_eq!(render("a \\\\ b", &ctx(&s, &b)), "a \\ b");
        assert_eq!(render("${Vehicle.Nope%{\\}}", &ctx(&s, &b)), "{}");
    }
}
