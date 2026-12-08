// SPDX-License-Identifier: Apache-2.0
//! Golden tests: the Rust renderer must reproduce the PIL-rendered
//! reference frames (tests/golden/*.ppm) byte-for-byte.
//!
//! Regenerate the references with `python3 tools/extract_font.py`.

use kuksa_oled_display::render::{render, Display, Frame, Line, StatusIcon};

fn load_ppm(path: &str) -> Vec<u8> {
    let raw = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {}", path, e));
    // Header: "P5\n<w> <h>\n255\n"
    let mut pos = 0;
    let mut fields = 0;
    while fields < 3 {
        let nl = raw[pos..].iter().position(|&b| b == b'\n').unwrap() + pos;
        let line = &raw[pos..nl];
        if !line.is_empty() && line[0] != b'#' {
            fields += 1;
        }
        pos = nl + 1;
    }
    assert_eq!(&raw[..2], b"P5", "expected P5 PPM");
    raw[pos..].to_vec()
}

fn check(name: &str, frame: Frame) {
    let expected = load_ppm(&format!("tests/golden/{}.ppm", name));
    let frame = render(&frame, &Display::default());
    let actual = frame.to_ppm();
    // Skip the PPM header comparison; only pixels matter.
    let header_end = {
        let mut pos = 0;
        let mut fields = 0;
        while fields < 3 {
            let nl = actual[pos..].iter().position(|&b| b == b'\n').unwrap() + pos;
            if !actual[pos..nl].is_empty() && actual[pos] != b'#' {
                fields += 1;
            }
            pos = nl + 1;
        }
        pos
    };
    // `expected` is already header-stripped by `load_ppm`.
    assert_eq!(
        &actual[header_end..],
        &expected[..],
        "golden frame '{}' differs (first diff at pixel {})",
        name,
        actual[header_end..]
            .iter()
            .zip(expected.iter())
            .position(|(a, b)| a != b)
            .unwrap_or(0)
    );
}

fn connected_frame(rate: &str) -> Frame {
    Frame::new(
        vec![
            Line::Pair("databroker".into(), "0.7.2".into()),
            Line::Pair("signal-provider".into(), "0.1.0".into()),
            Line::Full("273 VSS Signals 6 Actors".into()),
            Line::Pair("VSS Updates".into(), format!("{}/s", rate)),
        ],
        Some(StatusIcon::Check),
    )
}

#[test]
fn golden_static() {
    check("static", connected_frame("302"));
}

#[test]
fn golden_rate_low() {
    check("rate_low", connected_frame("187"));
}

#[test]
fn golden_system() {
    check(
        "system",
        Frame::new(
            vec![
                Line::Cells(vec![(4, "IP: 192.0.2.15".into())]),
                Line::Pair("MODE: MAXN".into(), "12.9V".into()),
                Line::Cells(vec![
                    (4, "CPU".into()),
                    (28, "GPU".into()),
                    (52, "RAM".into()),
                    (76, "DSK".into()),
                    (100, "PWR".into()),
                ]),
                Line::Cells(vec![
                    (4, "10%".into()),
                    (28, "0%".into()),
                    (52, "21%".into()),
                    (76, "43%".into()),
                    (100, "1.3W".into()),
                ]),
            ],
            Some(StatusIcon::Check),
        ),
    );
}

#[test]
fn golden_disconnected() {
    check(
        "disconnected",
        Frame::new(
            vec![
                Line::Pair("databroker".into(), String::new()),
                Line::Pair("signal-provider".into(), String::new()),
                Line::Full("Metadata: n/a".into()),
                Line::Pair("VSS Updates".into(), "--/s".into()),
            ],
            Some(StatusIcon::Warning),
        ),
    );
}
