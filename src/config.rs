// SPDX-License-Identifier: Apache-2.0
//! Optional configuration file `<executable>.yaml` (i.e.
//! `kuksa-oled-display.yaml`) in the working directory.
//!
//! All values are optional — anything not set falls back to the compiled
//! defaults in this module.  Command-line flags override the file.

use serde::Deserialize;

/// Config file name (matches the executable name).
pub const CONFIG_FILE: &str = "kuksa-oled-display.yaml";

/// Compiled-in defaults used when the config file (or a field) is absent.
impl Default for Config {
    fn default() -> Self {
        Self {
            broker: Some(crate::pages::DEFAULT_BROKER.to_string()),
            token: None,
            oled: OledConfig::default(),
            font: FontConfig::default(),
            serve: ServeConfig::default(),
            page: None,
            renderer: None,
            line_spacing: default_line_spacing(),
            margin_top: 0,
            margin_left: 0,
            log: None,
            nice: default_nice(),
            syslog: None,
        }
    }
}

fn default_line_spacing() -> usize {
    1
}

/// Top-level config file structure.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Databroker gRPC endpoint.
    pub broker: Option<String>,
    /// JWT file sent as the `auth-token` header.
    pub token: Option<String>,
    /// OLED panel settings.
    pub oled: OledConfig,
    /// Font settings.
    pub font: FontConfig,
    /// `serve` command settings.
    pub serve: ServeConfig,
    /// Page to render ('kuksa' or 'system').
    pub page: Option<String>,
    /// Frame output target: 'oled' (default), 'console' or 'gif'.
    pub renderer: Option<String>,
    /// Blank lines between two text lines (0 disables the gap).
    #[serde(default = "default_line_spacing")]
    pub line_spacing: usize,
    /// Blank pixel rows above the first text line (default 0).
    #[serde(default)]
    pub margin_top: usize,
    /// Blank pixel columns left of the text (default 0).
    #[serde(default)]
    pub margin_left: usize,
    /// Log level: error, warn, info (default) or debug.
    pub log: Option<String>,
    /// Process niceness for the serve loop (0..=19, default 10; 0 keeps
    /// the inherited priority).
    #[serde(default = "default_nice")]
    pub nice: i64,
    /// Syslog file for the built-in "syslog" page (None: auto-detect
    /// /var/log/syslog or /var/log/messages).
    pub syslog: Option<String>,
}

fn default_nice() -> i64 {
    10
}

/// OLED panel settings.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OledConfig {
    /// I2C bus number (`/dev/i2c-<bus>`).
    pub bus: u32,
    /// I2C address (hex string like "0x3c" or integer).
    #[serde(deserialize_with = "deserialize_addr")]
    pub addr: u16,
    /// Panel width in pixels.
    pub width: usize,
    /// Panel height in pixels (multiple of 8).
    pub height: usize,
}

impl Default for OledConfig {
    fn default() -> Self {
        Self {
            bus: 1,
            addr: crate::oled::DEFAULT_OLED_ADDR,
            width: crate::render::Display::default().width,
            height: crate::render::Display::default().height,
        }
    }
}

/// Font settings.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FontConfig {
    /// Built-in font name (see `--font-name`).  `None` uses the
    /// compiled-in default (dejavu-sans).
    pub name: Option<String>,
    /// Path to a TTF font file.  Cannot be combined with `name`.
    pub file: Option<String>,
    /// Font size in pixels (em) for scalable fonts; built-in bitmap
    /// fonts ignore it and render at their native size.
    pub size: f32,
}

impl Default for FontConfig {
    fn default() -> Self {
        Self {
            name: None,
            file: None,
            size: crate::fonts::DEFAULT_FONT_SIZE,
        }
    }
}

/// `serve` command settings.
#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ServeConfig {
    /// Refresh interval in seconds.
    pub interval: f64,
    /// Page rotation period in seconds (0 disables rotation).
    pub page_secs: f64,
}

impl Default for ServeConfig {
    fn default() -> Self {
        Self {
            interval: 1.0,
            page_secs: 5.0,
        }
    }
}

/// Accept the I2C address as a hex string ("0x3c") or as an integer.
fn deserialize_addr<'de, D>(deserializer: D) -> Result<u16, D::Error>
where
    D: serde::Deserializer<'de>,
{
    use serde::de::{self, Visitor};

    struct AddrVisitor;

    impl Visitor<'_> for AddrVisitor {
        type Value = u16;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an I2C address as hex string or integer")
        }
        fn visit_str<E: de::Error>(self, v: &str) -> Result<u16, E> {
            u16::from_str_radix(v.trim_start_matches("0x"), 16).map_err(de::Error::custom)
        }
        fn visit_u64<E: de::Error>(self, v: u64) -> Result<u16, E> {
            u16::try_from(v).map_err(de::Error::custom)
        }
    }

    deserializer.deserialize_any(AddrVisitor)
}

/// Load the config file from the working directory.  A missing file
/// yields the compiled defaults; a malformed file is a hard error.
pub fn load() -> Result<Config, String> {
    match std::fs::read_to_string(CONFIG_FILE) {
        Ok(text) => serde_yaml_ng::from_str(&text).map_err(|e| format!("{}: {}", CONFIG_FILE, e)),
        Err(_) => Ok(Config::default()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_code() {
        let c = Config::default();
        assert_eq!(c.broker.as_deref(), Some(crate::pages::DEFAULT_BROKER));
        assert_eq!(c.oled.bus, 1);
        assert_eq!(c.oled.addr, 0x3C);
        assert_eq!(c.oled.width, 128);
        assert_eq!(c.oled.height, 32);
        assert_eq!(c.serve.interval, 1.0);
        assert_eq!(c.serve.page_secs, 5.0);
        assert_eq!(c.page, None);
        assert_eq!(c.nice, 10);
    }

    #[test]
    fn nice_config_and_default() {
        let c: Config = serde_yaml_ng::from_str("nice: 3\n").unwrap();
        assert_eq!(c.nice, 3);
        let c: Config = serde_yaml_ng::from_str("\n").unwrap();
        assert_eq!(c.nice, 10);
    }

    #[test]
    fn syslog_config_and_default() {
        let c: Config = serde_yaml_ng::from_str("syslog: /var/log/custom.log\n").unwrap();
        assert_eq!(c.syslog.as_deref(), Some("/var/log/custom.log"));
        let c: Config = serde_yaml_ng::from_str("\n").unwrap();
        assert_eq!(c.syslog, None, "absent syslog falls back to auto-detect");
    }

    #[test]
    fn parse_full_config() {
        let yaml = "\
broker: http://10.0.0.5:8090
token: jwt.txt
oled:
  bus: 3
  addr: '0x3d'
  width: 128
  height: 64
serve:
  interval: 2.5
  page_secs: 0
page: system
";
        let c: Config = serde_yaml_ng::from_str(yaml).unwrap();
        assert_eq!(c.broker.as_deref(), Some("http://10.0.0.5:8090"));
        assert_eq!(c.token.as_deref(), Some("jwt.txt"));
        assert_eq!(c.oled.bus, 3);
        assert_eq!(c.oled.addr, 0x3D);
        assert_eq!(c.oled.height, 64);
        assert_eq!(c.serve.interval, 2.5);
        assert_eq!(c.serve.page_secs, 0.0);
        assert_eq!(c.page.as_deref(), Some("system"));
    }

    #[test]
    fn partial_config_keeps_defaults() {
        let c: Config = serde_yaml_ng::from_str("oled:\n  bus: 2\n").unwrap();
        assert_eq!(c.oled.bus, 2);
        assert_eq!(c.oled.addr, 0x3C); // default
        assert_eq!(c.broker.as_deref(), Some(crate::pages::DEFAULT_BROKER));
    }

    #[test]
    fn addr_accepts_integer() {
        let c: Config = serde_yaml_ng::from_str("oled:\n  addr: 60\n").unwrap();
        assert_eq!(c.oled.addr, 0x3C);
    }

    #[test]
    fn font_config_defaults_and_override() {
        let c: Config = serde_yaml_ng::from_str("font:\n  size: 12.0\n").unwrap();
        assert_eq!(c.font.name, None);
        assert_eq!(c.font.file, None);
        assert_eq!(c.font.size, 12.0);
        let c: Config =
            serde_yaml_ng::from_str("font:\n  name: spleen-5x8\n  size: 9.0\n").unwrap();
        assert_eq!(c.font.name.as_deref(), Some("spleen-5x8"));
        assert_eq!(c.font.size, 9.0);
        assert_eq!(Config::default().font.size, crate::fonts::DEFAULT_FONT_SIZE);
    }

    #[test]
    fn unknown_field_rejected() {
        assert!(serde_yaml_ng::from_str::<Config>("bogus: 1\n").is_err());
    }

    #[test]
    fn missing_file_yields_defaults() {
        // No config file in the crate root during tests.
        let c = load().unwrap();
        assert_eq!(c.oled.width, 128);
    }
}
