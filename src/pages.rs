// SPDX-License-Identifier: Apache-2.0
//! Display page definitions: the rotating pages and the line assembly
//! from a broker-state snapshot.

use crate::broker;
use crate::font::{text_width, Font};
use crate::render::{Frame, Line, StatusIcon};

/// Default Kuksa Databroker endpoint.
pub const DEFAULT_BROKER: &str = "http://127.0.0.1:55555";

/// Static identity line (second row).
pub const PROVIDER_LINE: &str = "signal-provider";

/// VSS paths of the system page.
pub const P_CPU: &str = "Vehicle.ControlUnit.Central.Health.Resources.Utilization.CPU";
pub const P_GPU: &str = "Vehicle.ControlUnit.Central.Health.Resources.Utilization.GPU";
pub const P_RAM: &str = "Vehicle.ControlUnit.Central.Health.Resources.Utilization.Memory";
pub const P_DSK: &str = "Vehicle.ControlUnit.Central.Health.Resources.Storage.FreePercent";
pub const P_MODE: &str = "Vehicle.Constants.System.Power.Mode";
pub const P_POWER: &str = "Vehicle.ControlUnit.Central.Health.Resources.Power";
pub const P_VBAT: &str = "Vehicle.Powertrain.TractionBattery.CurrentVoltage";
pub const P_IBAT: &str = "Vehicle.Powertrain.TractionBattery.CurrentCurrent";
pub const P_IP: &str = "Vehicle.Connectivity.DefaultIPv4Address";
pub const P_NET: &str = "Vehicle.Connectivity.Network.IsAvailable";

/// Charging indicator threshold (A, positive = charging).
pub const CHARGING_AMPS: f64 = 0.05;

/// The two rotating pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Kuksa,
    System,
}

impl Page {
    pub fn other(self) -> Page {
        match self {
            Page::Kuksa => Page::System,
            Page::System => Page::Kuksa,
        }
    }

    /// Parse a page name as accepted by `--page`.
    pub fn parse(name: &str) -> Option<Page> {
        match name {
            "kuksa" => Some(Page::Kuksa),
            "system" => Some(Page::System),
            _ => None,
        }
    }
}

/// Assemble the frame from a broker-state snapshot.  `blink` controls the
/// status icon (shown every other frame), `charge_blink` the charging
/// indicator on the system page.
pub fn frame(
    page: Page,
    state: &broker::State,
    rate: u64,
    blink: bool,
    charge_blink: bool,
    font: &Font,
) -> Frame {
    let connected = state.connected;
    let icon = if blink {
        Some(if connected {
            StatusIcon::Check
        } else {
            StatusIcon::Warning
        })
    } else {
        None
    };
    let lines: Vec<Line> = match page {
        Page::Kuksa => vec![
            Line::Pair(
                state
                    .server_name
                    .clone()
                    .unwrap_or_else(|| "Kuksa: connecting...".to_string()),
                state.server_version.clone().unwrap_or_default(),
            ),
            Line::Pair(
                PROVIDER_LINE.to_string(),
                state.provider_version.clone().unwrap_or_default(),
            ),
            if connected {
                Line::Full(format!(
                    "{} VSS Signals {} Actors",
                    state.signals, state.actors
                ))
            } else {
                Line::Full("Metadata: n/a".to_string())
            },
            Line::Pair(
                "VSS Updates".to_string(),
                if connected {
                    format!("{}/s", rate)
                } else {
                    "--/s".to_string()
                },
            ),
        ],
        Page::System => system_page(state, charge_blink, font),
    };
    Frame::new(lines, icon)
}

/// Build a frame from static text lines (`once --text`).  Lines beyond
/// the panel's row count are ignored at render time.
pub fn text_frame(text: &str) -> Frame {
    Frame::new(
        text.lines().map(|l| Line::Full(l.to_string())).collect(),
        None,
    )
}

/// Percent value of a watched signal as a whole number, e.g.
/// "10.9" -> "11%" (keeps the 24-px column grid collision-free).
fn pct(state: &broker::State, path: &str) -> String {
    match state.value(path).and_then(|v| v.parse::<f64>().ok()) {
        Some(v) => format!("{:.0}%", v),
        None => "-".to_string(),
    }
}

/// System page: load stats, power mode/power, battery voltage and the
/// charging indicator.  All values come from the VSS subscription; the IP
/// address shows "n/a" when no signal is available yet.
fn system_page(state: &broker::State, charge_blink: bool, font: &Font) -> Vec<Line> {
    // Charging: battery current positive above threshold.
    let charging = state
        .value(P_IBAT)
        .and_then(|v| v.parse::<f64>().ok())
        .is_some_and(|a| a > CHARGING_AMPS);

    // Disk: the catalog gives the free percentage; show used.
    let dsk = state
        .value(P_DSK)
        .and_then(|v| v.parse::<f64>().ok())
        .map(|free| format!("{:.0}%", 100.0 - free))
        .unwrap_or_else(|| "-".to_string());

    // Row 0: IP address (VSS Connectivity signals) + charging asterisk.
    let net_up = state.value(P_NET).is_some_and(|v| v == "true");
    let ip_label = match state.value(P_IP) {
        Some(ip) if net_up && !ip.is_empty() => format!("IP: {}", ip),
        Some(_) if net_up => "IP: -".to_string(),
        _ => "IP: offline".to_string(),
    };
    let mut row0 = vec![(4, ip_label.clone())];
    if charging && charge_blink {
        let ax = 4 + text_width(&ip_label, font) + 6;
        row0.push((ax, "*".to_string()));
    }

    vec![
        Line::Cells(row0),
        // (row 1: MODE + battery voltage, rows 2/3: load grid)
        Line::Pair(
            format!("MODE: {}", state.value(P_MODE).unwrap_or("-")),
            match state.value(P_VBAT) {
                Some(v) => format!("{}V", v),
                None => "-".to_string(),
            },
        ),
        Line::Cells(vec![
            (4, "CPU".into()),
            (28, "GPU".into()),
            (52, "RAM".into()),
            (76, "DSK".into()),
            (100, "PWR".into()),
        ]),
        Line::Cells(vec![
            (4, pct(state, P_CPU)),
            (28, pct(state, P_GPU)),
            (52, pct(state, P_RAM)),
            (76, dsk),
            (
                100,
                match state.value(P_POWER) {
                    Some(v) => format!("{}W", v),
                    None => "-".to_string(),
                },
            ),
        ]),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::{render, Display};

    fn test_font() -> Font {
        Font::default_font().unwrap()
    }

    /// Build a broker state with the given watch values.
    fn state_with(values: &[(&str, &str)]) -> broker::State {
        let bs = broker::BrokerState::new();
        bs.set_connected(true);
        bs.set_server("databroker", "0.7.2");
        bs.set_provider_version("0.1.0");
        bs.set_counts(273, 6);
        for (path, value) in values {
            bs.record_value(path, (*value).to_string());
        }
        bs.snapshot()
    }

    #[test]
    fn text_frame_lines() {
        let f = text_frame("one\ntwo");
        assert_eq!(f.lines.len(), 2);
        match &f.lines[0] {
            Line::Full(t) => assert_eq!(t, "one"),
            other => panic!("expected full line, got {:?}", other),
        }
        match &f.lines[1] {
            Line::Full(t) => assert_eq!(t, "two"),
            other => panic!("expected full line, got {:?}", other),
        }
        assert_eq!(f.icon, None);
        // More lines than the panel has rows: render() ignores the extras.
        let f = text_frame("a\nb\nc\nd\ne\nf");
        assert_eq!(f.lines.len(), 6);
    }

    #[test]
    fn page_rotation() {
        assert_eq!(Page::Kuksa.other(), Page::System);
        assert_eq!(Page::System.other(), Page::Kuksa);
    }

    #[test]
    fn page_parse() {
        assert_eq!(Page::parse("kuksa"), Some(Page::Kuksa));
        assert_eq!(Page::parse("system"), Some(Page::System));
        assert_eq!(Page::parse("nope"), None);
    }

    #[test]
    fn kuksa_page_connected() {
        let state = state_with(&[]);
        let f = frame(Page::Kuksa, &state, 302, true, false, &test_font());
        assert_eq!(f.icon, Some(StatusIcon::Check));
        match &f.lines[0] {
            Line::Pair(name, version) => {
                assert_eq!(name, "databroker");
                assert_eq!(version, "0.7.2");
            }
            other => panic!("expected pair, got {:?}", other),
        }
        match &f.lines[2] {
            Line::Full(text) => assert_eq!(text, "273 VSS Signals 6 Actors"),
            other => panic!("expected full line, got {:?}", other),
        }
    }

    #[test]
    fn kuksa_page_disconnected() {
        let state = broker::BrokerState::new().snapshot();
        let f = frame(Page::Kuksa, &state, 0, true, false, &test_font());
        assert_eq!(f.icon, Some(StatusIcon::Warning));
        match &f.lines[0] {
            Line::Pair(name, _) => assert_eq!(name, "Kuksa: connecting..."),
            other => panic!("expected pair, got {:?}", other),
        }
        match &f.lines[2] {
            Line::Full(text) => assert_eq!(text, "Metadata: n/a"),
            other => panic!("expected full line, got {:?}", other),
        }
        match &f.lines[3] {
            Line::Pair(_, rate) => assert_eq!(rate, "--/s"),
            other => panic!("expected pair, got {:?}", other),
        }
    }

    #[test]
    fn icon_blinking_toggles() {
        let state = state_with(&[]);
        assert!(frame(Page::Kuksa, &state, 0, true, false, &test_font())
            .icon
            .is_some());
        assert!(frame(Page::Kuksa, &state, 0, false, false, &test_font())
            .icon
            .is_none());
    }

    #[test]
    fn system_page_offline_ip() {
        let state = state_with(&[]);
        let f = frame(Page::System, &state, 0, false, false, &test_font());
        match &f.lines[0] {
            Line::Cells(cells) => assert_eq!(cells[0].1, "IP: offline"),
            other => panic!("expected cells, got {:?}", other),
        }
    }

    #[test]
    fn system_page_values() {
        let state = state_with(&[
            (P_IP, "192.0.2.15"),
            (P_NET, "true"),
            (P_MODE, "MAXN"),
            (P_VBAT, "12.9"),
            (P_CPU, "10.4"),
            (P_GPU, "0.2"),
            (P_RAM, "21.0"),
            (P_DSK, "57.0"),
            (P_POWER, "1.3"),
        ]);
        let f = frame(Page::System, &state, 0, false, false, &test_font());
        match &f.lines[0] {
            Line::Cells(cells) => assert_eq!(cells[0].1, "IP: 192.0.2.15"),
            other => panic!("expected cells, got {:?}", other),
        }
        match &f.lines[1] {
            Line::Pair(mode, vbat) => {
                assert_eq!(mode, "MODE: MAXN");
                assert_eq!(vbat, "12.9V");
            }
            other => panic!("expected pair, got {:?}", other),
        }
        // CPU 10.4 -> "10%", disk 57% free -> "43%" used.
        match &f.lines[3] {
            Line::Cells(cells) => {
                let vals: Vec<&str> = cells.iter().map(|(_, v)| v.as_str()).collect();
                assert_eq!(vals, vec!["10%", "0%", "21%", "43%", "1.3W"]);
            }
            other => panic!("expected cells, got {:?}", other),
        }
    }

    #[test]
    fn system_page_empty_ip_when_net_up() {
        let state = state_with(&[(P_NET, "true"), (P_IP, "")]);
        let f = frame(Page::System, &state, 0, false, false, &test_font());
        match &f.lines[0] {
            Line::Cells(cells) => assert_eq!(cells[0].1, "IP: -"),
            other => panic!("expected cells, got {:?}", other),
        }
    }

    #[test]
    fn charging_asterisk_blinks() {
        let values = [(P_IP, "10.0.0.1"), (P_NET, "true"), (P_IBAT, "2.5")];
        let state = state_with(&values);
        let with_star = frame(Page::System, &state, 0, false, true, &test_font());
        let without = frame(Page::System, &state, 0, false, false, &test_font());
        let stars = |f: &Frame| match &f.lines[0] {
            Line::Cells(cells) => cells.iter().any(|(_, v)| v == "*"),
            _ => false,
        };
        assert!(stars(&with_star));
        assert!(!stars(&without));
    }

    #[test]
    fn charging_below_threshold_no_asterisk() {
        let values = [(P_IP, "10.0.0.1"), (P_NET, "true"), (P_IBAT, "0.01")];
        let state = state_with(&values);
        let f = frame(Page::System, &state, 0, false, true, &test_font());
        match &f.lines[0] {
            Line::Cells(cells) => assert!(!cells.iter().any(|(_, v)| v == "*")),
            other => panic!("expected cells, got {:?}", other),
        }
    }

    #[test]
    fn system_page_missing_values_show_dash() {
        let state = state_with(&[]);
        let f = frame(Page::System, &state, 0, false, false, &test_font());
        match &f.lines[1] {
            Line::Pair(mode, vbat) => {
                assert_eq!(mode, "MODE: -");
                assert_eq!(vbat, "-");
            }
            other => panic!("expected pair, got {:?}", other),
        }
    }

    #[test]
    fn frame_renders_within_panel() {
        let state = state_with(&[]);
        for page in [Page::Kuksa, Page::System] {
            let fb = render(
                &frame(page, &state, 302, true, true, &test_font()),
                &Display::default(),
                &test_font(),
            );
            assert_eq!(fb.bytes.len(), 128 * 32 / 8);
            assert!(fb.bytes.iter().any(|&b| b != 0));
        }
    }
}
