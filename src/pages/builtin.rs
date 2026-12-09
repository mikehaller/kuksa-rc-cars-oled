// SPDX-License-Identifier: Apache-2.0
//! Built-in default pages, used when no `pages.yaml` exists.
//!
//! They only reference built-in variables and signals the RC-car
//! provider publishes; user layouts live in `pages.yaml` (see
//! [`super::userdefined`]).

/// Default Kuksa Databroker endpoint.
pub const DEFAULT_BROKER: &str = "http://127.0.0.1:55555";

/// Built-in default pages (rotation order = alphabetical by name).
pub(crate) const DEFAULT_PAGES: [(&str, &str); 2] = [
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
