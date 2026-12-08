// SPDX-License-Identifier: Apache-2.0
//! kuksa-oled-display — SSD1306 OLED status client (Kuksa Databroker).
//!
//! Shows live values from the Kuksa Databroker (VAL v2 gRPC) and rotates
//! between two pages every 5 seconds:
//!
//!   Page 1 (KuKa):   broker/provider versions, signal counts, update rate
//!   Page 2 (System): CPU/GPU/RAM/DSK load, power mode, module power,
//!                    battery voltage, charging indicator, IP address
//!
//! System-page values come from VSS signals already published through the
//! existing subscription (Utilization.CPU/GPU/Memory, Storage.FreePercent,
//! Power.Mode, Resources.Power, TractionBattery.*, Connectivity.*).
//!
//! Top-right icon blinks: check mark while connected, warning triangle
//! (with "!") while the connection is down.
//!
//! Usage examples:
//!
//!   kuksa-oled-display                          # broker on 127.0.0.1:55555
//!   kuksa-oled-display --broker 10.0.0.5:8090   # remote broker
//!   kuksa-oled-display --token jwt.txt          # JWT auth (auth-token header)
//!   kuksa-oled-display --dump frame.ppm         # one frame to a PPM file
//!
//! Exit: SIGINT/SIGTERM clears the panel before quitting.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use kuksa_oled_display::broker::{self, BrokerState};
use kuksa_oled_display::i2c::I2cBus;
use kuksa_oled_display::oled::{Ssd1306, DEFAULT_OLED_ADDR};
use kuksa_oled_display::pages::{self, Page};
use kuksa_oled_display::render::{render, Framebuffer};

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn install_signal_handlers() {
    unsafe {
        let handler: extern "C" fn(libc::c_int) = on_signal;
        let ptr = handler as *const ();
        libc::signal(libc::SIGINT, ptr as usize);
        libc::signal(libc::SIGTERM, ptr as usize);
    }
}

use pages::{
    DEFAULT_BROKER, P_CPU, P_DSK, P_GPU, P_IBAT, P_IP, P_MODE, P_NET, P_POWER, P_RAM, P_VBAT,
};

#[derive(Debug)]
struct Args {
    bus: u32,
    oled_addr: u16,
    interval: f64,
    broker: String,
    token: Option<String>,
    once: bool,
    dump: Option<String>,
    /// Debug: observe the broker for N seconds, print the state, exit.
    stats: Option<f64>,
    /// Debug: print every signal path from the metadata catalog.
    list: bool,
    /// Page rotation period in seconds (0 disables rotation).
    page_secs: f64,
    /// Force a single page ("kuksa" or "system"), disables rotation.
    page: Option<Page>,
}

fn parse_args() -> Args {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|a| a == "-h" || a == "--help") {
        print_help();
        std::process::exit(0);
    }
    match parse(&argv) {
        Ok(args) => args,
        Err(msg) => {
            eprintln!("error: {} (try --help)", msg);
            std::process::exit(2);
        }
    }
}

/// Parse the command line; returns `Err(message)` on invalid input.
fn parse(argv: &[String]) -> Result<Args, String> {
    let mut args = Args {
        bus: 1,
        oled_addr: DEFAULT_OLED_ADDR,
        interval: 1.0,
        broker: DEFAULT_BROKER.to_string(),
        token: None,
        once: false,
        dump: None,
        stats: None,
        list: false,
        page_secs: 5.0,
        page: None,
    };
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        let mut next = |name: &str, fail: &mut Option<String>| -> Option<String> {
            if i + 1 < argv.len() {
                i += 1;
                Some(argv[i].clone())
            } else {
                *fail = Some(format!("missing value for {}", name));
                None
            }
        };
        let mut fail: Option<String> = None;
        match arg {
            "--bus" => {
                args.bus = next("--bus", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(args.bus)
            }
            "--oled-addr" => {
                args.oled_addr = next("--oled-addr", &mut fail)
                    .and_then(|v| u16::from_str_radix(v.trim_start_matches("0x"), 16).ok())
                    .unwrap_or(args.oled_addr)
            }
            "--interval" => {
                args.interval = next("--interval", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0.0)
                    .unwrap_or(args.interval)
            }
            "--broker" => args.broker = next("--broker", &mut fail).unwrap_or(args.broker),
            "--token" => args.token = next("--token", &mut fail),
            "--stats" => {
                args.stats = next("--stats", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0.0)
            }
            "--once" => args.once = true,
            "--dump" => args.dump = next("--dump", &mut fail),
            "--list" => args.list = true,
            "--page-secs" => {
                args.page_secs = next("--page-secs", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v >= 0.0)
                    .unwrap_or(args.page_secs)
            }
            "--page" => {
                args.page = match next("--page", &mut fail).as_deref().and_then(Page::parse) {
                    Some(page) => Some(page),
                    None => {
                        fail = Some("--page expects 'kuksa' or 'system'".to_string());
                        None
                    }
                };
            }
            other => fail = Some(format!("unknown argument '{}'", other)),
        }
        if let Some(msg) = fail {
            return Err(msg);
        }
        i += 1;
    }
    // Broker endpoint must be a URI for tonic.
    if !args.broker.starts_with("http://") && !args.broker.starts_with("https://") {
        args.broker = format!("http://{}", args.broker);
    }
    Ok(args)
}

fn print_help() {
    println!(
        "kuksa-oled-display {} — SSD1306 OLED client for the Kuksa Databroker\n\
         \n\
         Options:\n\
         \x20 --broker URI         Kuksa Databroker gRPC endpoint\n\
         \x20                        (default {DEFAULT_BROKER})\n\
         \x20 --token FILE         JWT file sent as the auth-token header\n\
         \x20 --bus N              I2C bus for the OLED (default 1)\n\
         \x20 --oled-addr 0xADDR   SSD1306 address (default 0x3c)\n\
         \x20 --interval SECS      refresh interval (default 1.0)\n\
         \x20 --once               render one frame and exit\n\
         \x20 --dump FILE.PPM      write one PPM frame instead of using the panel\n\
         \x20 --stats SECS         observe the broker for SECS and print the state\n\
         \x20 --list               print every signal path from the catalog\n\
         \x20 --page-secs SECS     page rotation period (default 5.0, 0 = off)\n\
         \x20 --page NAME          force one page: 'kuksa' or 'system'\n\
         \x20 -h, --help           this text\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    let args = parse_args();
    install_signal_handlers();

    // Background gRPC client keeps the shared state fresh.
    let state = BrokerState::new();
    broker::spawn(
        state.clone(),
        args.broker.clone(),
        args.token.clone(),
        args.list,
    );

    // ---- debug path: observe the broker, print the state, no panel ----
    if let Some(secs) = args.stats {
        std::thread::sleep(Duration::from_secs_f64(secs));
        print_stats(&state.snapshot(), secs);
        return;
    }

    // ---- debug path: single frame to a PPM file, no hardware needed ----
    if let Some(path) = args.dump.clone() {
        // Wait for the connection plus a warm-up second so the rate line
        // shows a real per-second value, then render whatever we have.
        std::thread::sleep(Duration::from_secs(2));
        let page = args.page.unwrap_or(Page::Kuksa);
        let first = state.snapshot();
        std::thread::sleep(Duration::from_secs(1));
        let second = state.snapshot();
        let rate = second.updates.wrapping_sub(first.updates);
        dump_frame(&second, &path, page, rate);
        return;
    }

    // ---- normal path: drive the SSD1306 ----
    let interval = Duration::from_secs_f64(args.interval);
    let bus = I2cBus::open(args.bus).unwrap_or_else(|e| {
        panic!(
            "cannot open /dev/i2c-{}: {} (use --dump for a debug frame)",
            args.bus, e
        )
    });
    let panel =
        Ssd1306::new(bus, args.oled_addr).unwrap_or_else(|e| panic!("SSD1306 init failed: {}", e));

    render_loop(
        &state,
        &panel,
        interval,
        args.page_secs,
        args.page,
        args.once,
        &STOP,
    );
}

/// `--stats`: print a snapshot of the broker state to stdout.
fn print_stats(s: &broker::State, secs: f64) {
    println!(
        "broker:    {} {}",
        s.server_name.as_deref().unwrap_or("(no connection)"),
        s.server_version.as_deref().unwrap_or("")
    );
    println!("connected: {}", s.connected);
    println!(
        "provider:  {}",
        s.provider_version.as_deref().unwrap_or("?")
    );
    println!("signals:   {}", s.signals);
    println!("actors:    {}", s.actors);
    println!(
        "updates:   {} total, {:.1}/s over {:.1}s",
        s.updates,
        s.updates as f64 / secs,
        secs
    );
    for (name, path) in [
        ("cpu", P_CPU),
        ("gpu", P_GPU),
        ("ram", P_RAM),
        ("dsk_free", P_DSK),
        ("mode", P_MODE),
        ("power", P_POWER),
        ("vbatt", P_VBAT),
        ("ibatt", P_IBAT),
        ("net", P_NET),
        ("ip", P_IP),
    ] {
        println!(
            "{:<10} {}",
            format!("{}:", name),
            s.value(path).unwrap_or("?")
        );
    }
}

/// `--dump`: render one frame and write it as a PPM file.
fn dump_frame(state: &broker::State, path: &str, page: Page, rate: u64) {
    let frame = render(&pages::frame(page, state, rate, true, true));
    std::fs::write(path, frame.to_ppm()).unwrap_or_else(|e| panic!("cannot write {}: {}", path, e));
    eprintln!("wrote {} (page {:?})", path, page);
}

/// Anything that can display a frame (real panel or mock in tests).
pub trait Panel {
    fn write_frame(&self, frame: &Framebuffer) -> io::Result<()>;
    fn clear(&self) -> io::Result<()>;
}

impl Panel for Ssd1306<I2cBus> {
    fn write_frame(&self, frame: &Framebuffer) -> io::Result<()> {
        Ssd1306::write_frame(self, &frame.0)
    }
    fn clear(&self) -> io::Result<()> {
        Ssd1306::clear(self)
    }
}

/// Render loop: rotates pages, writes frames until `stop` is set or
/// `once` is true, and clears the panel on the way out.
fn render_loop<P: Panel>(
    state: &BrokerState,
    panel: &P,
    interval: Duration,
    page_secs: f64,
    pinned: Option<Page>,
    once: bool,
    stop: &AtomicBool,
) {
    // Updates seen since the previous frame — the per-second rate.
    let mut last_updates = 0u64;
    let mut frame_no = 0u64;
    let mut page = pinned.unwrap_or(Page::Kuksa);
    let mut page_start = std::time::Instant::now();

    while !stop.load(Ordering::Relaxed) {
        // Page rotation (unless pinned via --page or disabled).
        if pinned.is_none() && page_secs > 0.0 && page_start.elapsed().as_secs_f64() >= page_secs {
            page = page.other();
            page_start = std::time::Instant::now();
        }
        let snapshot = state.snapshot();
        let rate = snapshot.updates.wrapping_sub(last_updates);
        last_updates = snapshot.updates;
        // Icon and charging asterisk blink on opposite phases so both stay
        // readable at the same time.
        let blink = frame_no.is_multiple_of(2);
        let frame = render(&pages::frame(page, &snapshot, rate, blink, !blink));
        frame_no += 1;
        if let Err(e) = panel.write_frame(&frame) {
            eprintln!("OLED write failed: {}", e);
        }
        if once {
            break;
        }
        // Sleep in small slices so SIGINT stays responsive.
        let slice = interval.min(Duration::from_millis(50));
        let mut waited = Duration::ZERO;
        while waited < interval && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(slice);
            waited += slice;
        }
    }

    // Clear the panel on the way out (best effort).
    let _ = panel.clear();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn defaults() {
        let a = args(&[]).unwrap();
        assert_eq!(a.bus, 1);
        assert_eq!(a.oled_addr, DEFAULT_OLED_ADDR);
        assert_eq!(a.interval, 1.0);
        assert_eq!(a.broker, DEFAULT_BROKER);
        assert_eq!(a.page_secs, 5.0);
        assert_eq!(a.page, None);
        assert!(!a.once && !a.list);
    }

    #[test]
    fn all_options() {
        let a = args(&[
            "--bus",
            "3",
            "--oled-addr",
            "0x3d",
            "--interval",
            "2.5",
            "--broker",
            "10.0.0.5:8090",
            "--token",
            "jwt.txt",
            "--page-secs",
            "0",
            "--page",
            "system",
            "--once",
            "--list",
        ])
        .unwrap();
        assert_eq!(a.bus, 3);
        assert_eq!(a.oled_addr, 0x3d);
        assert_eq!(a.interval, 2.5);
        assert_eq!(a.broker, "http://10.0.0.5:8090"); // scheme added
        assert_eq!(a.token.as_deref(), Some("jwt.txt"));
        assert_eq!(a.page_secs, 0.0);
        assert_eq!(a.page, Some(Page::System));
        assert!(a.once && a.list);
    }

    #[test]
    fn broker_uri_kept() {
        let a = args(&["--broker", "https://broker.example:443"]).unwrap();
        assert_eq!(a.broker, "https://broker.example:443");
    }

    #[test]
    fn unknown_argument_fails() {
        assert!(args(&["--nope"]).is_err());
    }

    #[test]
    fn missing_value_fails() {
        assert!(args(&["--bus"]).is_err());
    }

    #[test]
    fn bad_page_fails() {
        assert!(args(&["--page", "bogus"]).is_err());
    }

    #[test]
    fn invalid_interval_falls_back_to_default() {
        let a = args(&["--interval", "-1"]).unwrap();
        assert_eq!(a.interval, 1.0);
    }

    /// Mock panel that records every frame it receives.
    #[derive(Default)]
    struct MockPanel {
        frames: std::sync::Mutex<Vec<Framebuffer>>,
        cleared: std::sync::atomic::AtomicBool,
    }

    impl Panel for MockPanel {
        fn write_frame(&self, frame: &Framebuffer) -> io::Result<()> {
            self.frames.lock().unwrap().push(frame.clone());
            Ok(())
        }
        fn clear(&self) -> io::Result<()> {
            self.cleared.store(true, Ordering::Relaxed);
            Ok(())
        }
    }

    fn broker_state() -> BrokerState {
        let bs = BrokerState::new();
        bs.set_server("databroker", "0.7.2");
        bs.set_counts(273, 6);
        bs.set_connected(true);
        bs
    }

    #[test]
    fn render_loop_once_writes_one_frame_and_clears() {
        let panel = MockPanel::default();
        let stop = AtomicBool::new(false);
        render_loop(
            &broker_state(),
            &panel,
            Duration::from_millis(1),
            5.0,
            None,
            true,
            &stop,
        );
        assert_eq!(panel.frames.lock().unwrap().len(), 1);
        assert!(panel.cleared.load(Ordering::Relaxed));
    }

    #[test]
    fn render_loop_stops_on_flag() {
        let panel = MockPanel::default();
        // Interval long enough that only the stop flag can end the loop.
        let frames = run_for(panel, 0.0, None, Duration::from_millis(20));
        assert!(!frames.is_empty(), "expected at least one frame");
    }

    #[test]
    fn print_stats_runs() {
        let bs = BrokerState::new();
        bs.set_server("mock", "1.0");
        bs.set_connected(true);
        bs.add_updates(42);
        bs.record_value(P_CPU, "10".to_string());
        print_stats(&bs.snapshot(), 2.0);
    }

    #[test]
    fn dump_frame_writes_ppm() {
        let bs = BrokerState::new();
        bs.set_server("mock", "1.0");
        bs.set_connected(true);
        let path = std::env::temp_dir().join("kuksa-oled-test-dump.ppm");
        let path_str = path.to_str().unwrap().to_string();
        dump_frame(&bs.snapshot(), &path_str, Page::Kuksa, 7);
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[..6], b"P5\n128");
        assert!(data.windows(2).any(|w| w == [255, 0]), "expected some ink");
        std::fs::remove_file(&path).ok();
    }

    /// Render the frame the loop would produce for `page` in blink phase.
    fn expected(state: &BrokerState, page: Page, frame_no: u64) -> Framebuffer {
        let blink = frame_no.is_multiple_of(2);
        render(&pages::frame(page, &state.snapshot(), 0, blink, !blink))
    }

    /// Run the loop for ~60 ms, then stop it via the flag.
    fn run_for(
        panel: MockPanel,
        page_secs: f64,
        pinned: Option<Page>,
        interval: Duration,
    ) -> Vec<Framebuffer> {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            s.store(true, Ordering::Relaxed);
        });
        render_loop(
            &broker_state(),
            &panel,
            interval,
            page_secs,
            pinned,
            false,
            &stop,
        );
        std::mem::take(&mut *panel.frames.lock().unwrap())
    }

    #[test]
    fn render_loop_rotation_disabled_keeps_kuksa() {
        // page_secs = 0 disables rotation: all frames are the Kuksa page.
        let frames = run_for(MockPanel::default(), 0.0, None, Duration::ZERO);
        assert!(frames.len() >= 2, "expected several frames");
        let state = broker_state();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f, &expected(&state, Page::Kuksa, i as u64));
        }
    }

    #[test]
    fn render_loop_rotates_pages() {
        // page_secs = 0.001 with a 2 ms interval: the loop rotates
        // between the pages.  Exact rotation timing depends on the
        // scheduler, so we only require that both pages show up and that
        // every frame matches one of the possible renderings.
        let frames = run_for(MockPanel::default(), 0.001, None, Duration::from_millis(5));
        assert!(
            frames.len() >= 2,
            "expected several frames, got {}",
            frames.len()
        );
        let state = broker_state();
        let mut saw_kuksa = false;
        let mut saw_system = false;
        for f in &frames {
            let is_kuksa = (0..2).any(|i| f == &expected(&state, Page::Kuksa, i));
            let is_system = (0..2).any(|i| f == &expected(&state, Page::System, i));
            assert!(is_kuksa || is_system, "unexpected frame rendered");
            saw_kuksa |= is_kuksa;
            saw_system |= is_system;
        }
        assert!(saw_kuksa && saw_system, "expected both pages to render");
    }

    #[test]
    fn render_loop_pinned_page_never_rotates() {
        let frames = run_for(
            MockPanel::default(),
            0.001,
            Some(Page::System),
            Duration::ZERO,
        );
        let state = broker_state();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f, &expected(&state, Page::System, i as u64), "frame {}", i);
        }
    }
}
