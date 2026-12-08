// SPDX-License-Identifier: Apache-2.0
//! Debug helper: renders the golden "static" frame and writes a PPM, so
//! `python3 tools/extract_font.py` output can be diffed against Rust.
//! (cargo run --example dump_static > /tmp/rust.ppm)

use kuksa_oled_display::render::{render, Display, Frame, Line, StatusIcon};

fn main() {
    let frame = Frame::new(
        vec![
            Line::Pair("databroker".into(), "0.7.2".into()),
            Line::Pair("signal-provider".into(), "0.1.0".into()),
            Line::Full("273 VSS Signals, 6 Actors".into()),
            Line::Pair("VSS Updates".into(), "302/s".into()),
        ],
        Some(StatusIcon::Check),
    );
    std::io::Write::write_all(
        &mut std::io::stdout(),
        &render(&frame, &Display::default()).to_ppm(),
    )
    .unwrap();
}
