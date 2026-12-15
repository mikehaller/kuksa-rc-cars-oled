// SPDX-License-Identifier: Apache-2.0
//! kuksa-oled-display — SSD1306 OLED status client (Kuksa Databroker).
//!
//! Subcommands:
//!
//!   serve    render pages on the OLED until SIGINT/SIGTERM
//!   check    validate config, hardware and broker connectivity, then exit
//!   dump     render one page and write it to an image file
//!   signals  list all VSS signal paths from the databroker catalog
//!   once     render a single page (--page) or static text (--text), then exit
//!   clear    turn all OLED pixels off, then exit
//!
//! Running without a command prints `--help`.
//!
//! Usage examples:
//!
//!   kuksa-oled-display serve                          # default: 127.0.0.1:55555
//!   kuksa-oled-display serve --broker 10.0.0.5:8090   # remote broker
//!   kuksa-oled-display serve --token jwt.txt          # JWT auth (auth-token header)
//!   kuksa-oled-display dump --outfile frame.ppm       # one frame to a PPM file
//!   kuksa-oled-display once --text "Hello\nWorld"     # static text on the panel
//!
//! Exit: SIGINT/SIGTERM clears the panel before quitting (`serve`).

use std::cell::RefCell;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kuksa_oled_display::broker::{self, BrokerState};
use kuksa_oled_display::config;
use kuksa_oled_display::fonts::{self, Font};
use kuksa_oled_display::i2c::I2cBus;
use kuksa_oled_display::oled::Ssd1306;
use kuksa_oled_display::pages::{self, PageSet};
use kuksa_oled_display::render::{self, render, Display, Framebuffer};
use kuksa_oled_display::syslog;
use kuksa_oled_display::{log, log_debug, log_error, log_info, log_warn};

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

use pages::DEFAULT_BROKER;

/// What the program should do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    /// Run until SIGINT/SIGTERM, rotating pages on the OLED.
    Serve,
    /// Validate config, hardware and broker connectivity, then exit.
    Check,
    /// Render one page and write it to an image file.
    Dump,
    /// List all VSS signal paths from the databroker catalog.
    Signals,
    /// Render a single page (--page) or static text (--text), then exit.
    Once,
    /// Turn all OLED pixels off, then exit.
    Clear,
}

impl Command {
    fn parse(name: &str) -> Option<Command> {
        match name {
            "serve" => Some(Command::Serve),
            "check" => Some(Command::Check),
            "dump" => Some(Command::Dump),
            "signals" => Some(Command::Signals),
            "once" => Some(Command::Once),
            "clear" => Some(Command::Clear),
            _ => None,
        }
    }
}

/// Where rendered frames go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Renderer {
    /// Drive the SSD1306 panel over I2C.
    Oled,
    /// Print frames as ASCII art to stdout (no hardware needed).
    Console,
    /// Record frames in memory and write them as an animated GIF
    /// (`--outfile`) — for visual inspection without hardware.
    Gif,
}

impl Renderer {
    fn parse(name: &str) -> Option<Renderer> {
        match name {
            "oled" => Some(Renderer::Oled),
            "console" => Some(Renderer::Console),
            "gif" => Some(Renderer::Gif),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Renderer::Oled => "oled",
            Renderer::Console => "console",
            Renderer::Gif => "gif",
        }
    }
}

/// Parsed command line as given (`None` = flag not set on the CLI).
#[derive(Debug, PartialEq)]
struct RawCli {
    command: Command,
    broker: Option<String>,
    token: Option<String>,
    bus: Option<u32>,
    oled_addr: Option<u16>,
    /// Panel geometry in pixels.
    oled_width: Option<usize>,
    oled_height: Option<usize>,
    /// Blank lines between two text lines.
    line_spacing: Option<usize>,
    /// Blank pixel rows above the first text line.
    margin_top: Option<usize>,
    /// Blank pixel columns left of the text.
    margin_left: Option<usize>,
    /// Log level name (error/warn/info/debug).
    log: Option<String>,
    /// `serve` only: refresh interval in seconds.
    interval: Option<f64>,
    /// `serve` only: page rotation period in seconds (0 disables).
    page_secs: Option<f64>,
    /// Page selection: `serve` pins one page, `once` requires it.
    page: Option<String>,
    /// `serve` only: comma-separated page rotation order.
    pages: Option<String>,
    /// `once` only: static text lines to render (repeatable).
    text: Vec<String>,
    /// `dump` only: output image file.
    outfile: Option<String>,
    /// Built-in font name (compiled into the binary).
    font_name: Option<String>,
    /// TTF font file to load at runtime.
    font_file: Option<String>,
    /// Font size in pixels (tallest ASCII glyph ink height).
    font_size: Option<f32>,
    /// Frame output target: 'oled' (default) or 'console'.
    renderer: Option<String>,
    /// Process niceness for the serve loop (lower priority on shared
    /// or embedded systems; 0 keeps the inherited priority).
    nice: Option<i64>,
    /// Syslog file for the built-in "syslog" page (auto-detected).
    syslog: Option<String>,
}

/// Resolved settings: CLI flags override the config file, the config
/// file overrides the compiled-in defaults.
#[derive(Debug, PartialEq)]
struct Cli {
    command: Command,
    broker: String,
    token: Option<String>,
    bus: u32,
    oled_addr: u16,
    /// Panel geometry in pixels.
    oled_width: usize,
    oled_height: usize,
    /// Blank lines between two text lines (0 disables the gap).
    line_spacing: usize,
    /// Blank pixel rows above the first text line (default 0).
    margin_top: usize,
    /// Blank pixel columns left of the text (default 0).
    margin_left: usize,
    /// `serve` only: refresh interval in seconds.
    interval: f64,
    /// `serve` only: page rotation period in seconds (0 disables).
    page_secs: f64,
    /// Page selection: `serve` pins one page, `once` requires it.
    page: Option<String>,
    /// `serve` only: page rotation order (None: the pages.yaml order).
    pages: Option<Vec<String>>,
    /// `once` only: static text lines to render.
    text: Option<String>,
    /// `dump` only: output image file.
    outfile: Option<String>,
    /// Built-in font name (None: compiled-in default).
    font_name: Option<String>,
    /// TTF font file to load at runtime.
    font_file: Option<String>,
    /// Font size in pixels (tallest ASCII glyph ink height).
    font_size: f32,
    /// Frame output target.
    renderer: Renderer,
    /// Global log level (default info).
    log_level: log::Level,
    /// Process niceness for the serve loop (default 10).
    nice: i64,
    /// Syslog file for the built-in "syslog" page (None: auto-detect).
    syslog: Option<String>,
}

/// Parse the comma-separated `--pages` list: trim entries, drop empty
/// ones; at least one name is required when the flag is present.
fn parse_pages_list(raw: Option<&str>) -> Result<Option<Vec<String>>, String> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    let list: Vec<String> = raw
        .split(',')
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
        .collect();
    if list.is_empty() {
        return Err("--pages requires at least one page name".to_string());
    }
    Ok(Some(list))
}

/// Merge raw CLI flags over the config file and validate the result.
fn resolve(raw: &RawCli, cfg: &config::Config) -> Result<Cli, String> {
    let defaults = config::Config::default();
    let mut broker = raw
        .broker
        .clone()
        .or(cfg.broker.clone())
        .or(defaults.broker.clone())
        .expect("compiled default");
    // Broker endpoint must be a URI for tonic.
    if !broker.starts_with("http://") && !broker.starts_with("https://") {
        broker = format!("http://{}", broker);
    }
    let cli = Cli {
        command: raw.command,
        broker,
        token: raw.token.clone().or(cfg.token.clone()),
        bus: raw.bus.unwrap_or(cfg.oled.bus),
        oled_addr: raw.oled_addr.unwrap_or(cfg.oled.addr),
        oled_width: raw.oled_width.unwrap_or(cfg.oled.width),
        oled_height: raw.oled_height.unwrap_or(cfg.oled.height),
        interval: raw.interval.unwrap_or(cfg.serve.interval),
        page_secs: raw.page_secs.unwrap_or(cfg.serve.page_secs),
        // Page names are validated against the page configuration in
        // the commands (they need to read `pages.yaml` first).
        page: raw.page.clone().or(cfg.page.clone()),
        pages: parse_pages_list(raw.pages.as_deref())?,
        text: if raw.text.is_empty() {
            None
        } else {
            Some(raw.text.join("\n"))
        },
        outfile: raw.outfile.clone(),
        line_spacing: raw.line_spacing.unwrap_or(cfg.line_spacing),
        margin_top: raw.margin_top.unwrap_or(cfg.margin_top),
        margin_left: raw.margin_left.unwrap_or(cfg.margin_left),
        log_level: log::Level::parse(
            &raw.log
                .clone()
                .or(cfg.log.clone())
                .unwrap_or_else(|| "info".to_string()),
        )
        .ok_or_else(|| {
            format!(
                "invalid log level '{}' (valid: {})",
                raw.log.as_deref().unwrap_or("?"),
                log::Level::NAMES
            )
        })?,
        font_name: raw.font_name.clone().or(cfg.font.name.clone()),
        font_file: raw.font_file.clone().or(cfg.font.file.clone()),
        font_size: raw.font_size.unwrap_or(cfg.font.size),
        renderer: match raw.renderer.as_deref().or(cfg.renderer.as_deref()) {
            None => Renderer::Oled,
            Some(name) => Renderer::parse(name)
                .ok_or_else(|| format!("renderer '{}' is not 'oled', 'console' or 'gif'", name))?,
        },
        nice: raw.nice.unwrap_or(cfg.nice),
        syslog: raw.syslog.clone().or(cfg.syslog.clone()),
    };
    // Nice values: 0..=19 — only lowering the priority is supported
    // (raising it needs extra privileges and is no embedded-friendly
    // default anyway).
    if !(0..=19).contains(&cli.nice) {
        return Err(format!("--nice {} is out of range 0..=19", cli.nice));
    }
    // The line gap must not exceed the panel height.
    if cli.line_spacing > cli.oled_height {
        return Err(format!(
            "--line-spacing {} exceeds the panel height {}",
            cli.line_spacing, cli.oled_height
        ));
    }
    // Margins leave no room left for text: reject rather than render
    // an empty panel.
    if cli.margin_top >= cli.oled_height {
        return Err(format!(
            "--margin-top {} leaves no rows on a {} px panel",
            cli.margin_top, cli.oled_height
        ));
    }
    if cli.margin_left >= cli.oled_width {
        return Err(format!(
            "--margin-left {} leaves no columns on a {} px panel",
            cli.margin_left, cli.oled_width
        ));
    }
    // Font selection: a built-in name and a file are mutually exclusive,
    // and a built-in name must actually exist.
    if cli.font_name.is_some() && cli.font_file.is_some() {
        return Err("'font-name' and 'font-file' are mutually exclusive".to_string());
    }
    if let Some(name) = cli.font_name.as_deref() {
        if !fonts::is_built_in(name) {
            return Err(format!(
                "unknown built-in font '{}' (available: {})",
                name,
                fonts::built_in_names().join(", ")
            ));
        }
    }
    // Command-specific requirements.
    match cli.command {
        Command::Once if cli.page.is_none() && cli.text.is_none() => {
            return Err("'once' requires --page <name> or --text <lines>".to_string())
        }
        Command::Dump if cli.outfile.is_none() => {
            return Err("'dump' requires --outfile <file>".to_string())
        }
        Command::Dump | Command::Clear | Command::Check | Command::Signals
            if cli.renderer != Renderer::Oled =>
        {
            return Err(format!(
                "--renderer {} is only valid for 'serve' or 'once'",
                cli.renderer.name()
            ))
        }
        Command::Once | Command::Serve
            if cli.renderer == Renderer::Gif && cli.outfile.is_none() =>
        {
            return Err("'--renderer gif' requires --outfile <file>".to_string())
        }
        _ => {}
    }
    // --outfile is the dump image target, or the GIF target for
    // serve/once with the gif renderer — nothing else may set it.
    let outfile_ok = matches!(
        (cli.command, cli.renderer),
        (Command::Dump, _) | (Command::Once | Command::Serve, Renderer::Gif)
    );
    if cli.outfile.is_some() && !outfile_ok {
        return Err(
            "--outfile is valid for 'dump', or for 'serve'/'once' with '--renderer gif'"
                .to_string(),
        );
    }
    Ok(cli)
}

/// Outcome of parsing: either a raw command line, or `--help`/`--version`.
#[derive(Debug, PartialEq)]
#[allow(clippy::large_enum_variant)] // RawCli is only built on the CLI path
enum ParseResult {
    Cli(RawCli),
    Help,
    Version,
}

fn parse_args() -> ParseResult {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    match parse(&argv) {
        Ok(result) => result,
        Err(msg) => {
            eprintln!("error: {} (try --help)", msg);
            std::process::exit(2);
        }
    }
}

/// Parse the command line; returns `Err(message)` on invalid input.
fn parse(argv: &[String]) -> Result<ParseResult, String> {
    if argv.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(ParseResult::Help);
    }
    if argv.iter().any(|a| a == "--version" || a == "-V") {
        return Ok(ParseResult::Version);
    }

    // First pass: find the subcommand (the first positional argument).
    let mut command: Option<Command> = None;
    let mut positional_seen = false;
    let mut i = 0;
    while i < argv.len() {
        let arg = argv[i].as_str();
        if arg.starts_with('-') {
            // Options that take a value consume the next argument.
            if matches!(
                arg,
                "--broker"
                    | "--token"
                    | "--bus"
                    | "--oled-addr"
                    | "--oled-width"
                    | "--oled-height"
                    | "--line-spacing"
                    | "--font-name"
                    | "--font-file"
                    | "--font-size"
                    | "--interval"
                    | "--page-secs"
                    | "--log"
                    | "--margin-top"
                    | "--margin-left"
                    | "--page"
                    | "--pages"
                    | "--text"
                    | "--outfile"
                    | "--renderer"
                    | "--nice"
                    | "--syslog"
            ) {
                i += 1;
            } else if !matches!(arg, "-h" | "--help" | "-V" | "--version") {
                return Err(format!("unknown argument '{}'", arg));
            }
        } else if command.is_none() && !positional_seen {
            command = Command::parse(arg);
            positional_seen = true;
            if command.is_none() {
                return Err(format!("unknown command '{}'", arg));
            }
        } else {
            return Err(format!("unexpected argument '{}'", arg));
        }
        i += 1;
    }
    let command = match command {
        // No command on the command line: call --help.
        None => return Ok(ParseResult::Help),
        Some(c) => c,
    };

    let mut cli = RawCli {
        command,
        broker: None,
        token: None,
        bus: None,
        oled_addr: None,
        oled_width: None,
        oled_height: None,
        interval: None,
        page_secs: None,
        page: None,
        pages: None,
        text: Vec::new(),
        outfile: None,
        line_spacing: None,
        margin_top: None,
        margin_left: None,
        log: None,
        font_name: None,
        font_file: None,
        font_size: None,
        renderer: None,
        nice: None,
        syslog: None,
    };
    i = 0;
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
            "-h" | "--help" | "--version" | "-V" => {} // handled above
            "--broker" => cli.broker = next("--broker", &mut fail),
            "--token" => cli.token = next("--token", &mut fail),
            "--bus" => cli.bus = next("--bus", &mut fail).and_then(|v| v.parse().ok()),
            "--oled-addr" => {
                cli.oled_addr = next("--oled-addr", &mut fail)
                    .and_then(|v| u16::from_str_radix(v.trim_start_matches("0x"), 16).ok())
            }
            "--oled-width" => {
                cli.oled_width = next("--oled-width", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0)
            }
            "--oled-height" => {
                cli.oled_height = next("--oled-height", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0 && v % 8 == 0)
            }
            "--interval" => {
                if cli.command != Command::Serve {
                    return Err("--interval is only valid for 'serve'".to_string());
                }
                cli.interval = next("--interval", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0.0)
            }
            "--page-secs" => {
                if cli.command != Command::Serve {
                    return Err("--page-secs is only valid for 'serve'".to_string());
                }
                cli.page_secs = next("--page-secs", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v >= 0.0)
            }
            "--page" => cli.page = next("--page", &mut fail),
            "--pages" => {
                if cli.command != Command::Serve {
                    return Err("--pages is only valid for 'serve'".to_string());
                }
                cli.pages = next("--pages", &mut fail);
            }
            "--text" => {
                if let Some(t) = next("--text", &mut fail) {
                    cli.text.push(t);
                }
            }
            "--line-spacing" => {
                cli.line_spacing = next("--line-spacing", &mut fail).and_then(|v| v.parse().ok())
            }
            "--log" => cli.log = next("--log", &mut fail),
            "--margin-top" => {
                cli.margin_top = next("--margin-top", &mut fail).and_then(|v| v.parse().ok())
            }
            "--margin-left" => {
                cli.margin_left = next("--margin-left", &mut fail).and_then(|v| v.parse().ok())
            }
            "--font-name" => cli.font_name = next("--font-name", &mut fail),
            "--font-file" => cli.font_file = next("--font-file", &mut fail),
            "--font-size" => {
                cli.font_size = next("--font-size", &mut fail)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v > 0.0)
            }
            "--outfile" => {
                // Validity depends on the command *and* the renderer,
                // so it is checked in resolve().
                cli.outfile = next("--outfile", &mut fail);
            }
            "--renderer" => cli.renderer = next("--renderer", &mut fail),
            "--nice" => cli.nice = next("--nice", &mut fail).and_then(|v| v.parse().ok()),
            "--syslog" => cli.syslog = next("--syslog", &mut fail),
            other if !other.starts_with('-') => {} // the command itself
            other => fail = Some(format!("unknown argument '{}'", other)),
        }
        if let Some(msg) = fail {
            return Err(msg);
        }
        i += 1;
    }

    Ok(ParseResult::Cli(cli))
}

fn print_help() {
    println!(
        "kuksa-oled-display {} — SSD1306 OLED client for the Kuksa Databroker\n\
         \n\
         Usage: kuksa-oled-display [OPTIONS] <COMMAND>\n\
         \n\
         Commands:\n\
         \x20 serve      run until SIGINT/SIGTERM, rotating pages on the OLED\n\
         \x20 check      validate config, hardware and broker connectivity, then exit\n\
         \x20 dump       render one page and write it to an image file\n\
         \x20 signals    list all VSS signal paths from the databroker catalog\n\
         \x20 once       render a single page (--page) or text (--text), then exit\n\
         \x20 clear      turn all OLED pixels off, then exit\n\
         \n\
         Options:\n\
         \x20 --broker URI         Kuksa Databroker gRPC endpoint\n\
         \x20                        (default {DEFAULT_BROKER})\n\
         \x20 --token FILE         JWT file sent as the auth-token header\n\
         \x20 --bus N              I2C bus for the OLED (default 1)\n\
         \x20 --oled-addr 0xADDR   SSD1306 address (default 0x3c)\n\
         \x20 --oled-width N       panel width in pixels (default 128)\n\
         \x20 --oled-height N      panel height in pixels, multiple of 8\n\
         \x20                        (default 32)\n\
         \x20 --line-spacing N     blank lines between two text lines\n\
         \x20                        (0 disables the gap, default 1)\n\
         \x20 --log LEVEL          log level: error, warn, info (default)\n\
         \x20                        or debug\n\
         \x20 --margin-top N       blank pixel rows above the text\n\
         \x20                        (default 0)\n\
         \x20 --margin-left N      blank pixel columns left of the\n\
         \x20                        text (default 0)\n\
         \x20 --page NAME          page to render: a name from 'pages.yaml'\n\
         \x20                        (or built-in 'kuksa'/'system'); serve:\n\
         \x20                        pin one page, once: required\n\
         \x20 --pages LIST         (serve) rotate these comma-separated\n\
         \x20                        pages in this order (overrides the\n\
         \x20                        'order' list in pages.yaml)\n\
         \x20 --text LINES         (once) render these text lines; repeat\n\
         \x20                        the flag for more lines, '\\n' splits\n\
         \x20 --outfile FILE       (dump) output image file (.ppm or\n\
         \x20                        .png by extension); with\n\
         \x20                        '--renderer gif' the GIF target\n\
         \x20                        (serve/once)\n\
         \x20 --font-name NAME      built-in font compiled into the binary:\n\
         \x20                        'spleen-5x8' (default), 'tom-thumb',\n\
         \x20                        'tom-thumb-monospace' or 'dejavu-sans'\n\
         \x20 --font-file PATH       TTF font file loaded at runtime (cannot\n\
         \x20                        be combined with --font-name)\n\
         \x20 --font-size PX         font size in pixels (em) for scalable\n\
         \x20                        fonts; built-in bitmap fonts always\n\
         \x20                        render at their native size (default 7.0)\n\
         \x20 --renderer NAME      frame output: 'oled' (default),\n\
         \x20                        'console' (ASCII art on stdout) or\n\
         \x20                        'gif' (animated GIF to --outfile;\n\
         \x20                        serve/once only)\n\
         \x20 --interval SECS      (serve) refresh interval (default 1.0)\n\
         \x20 --page-secs SECS     (serve) page rotation period (default 5.0, 0 = off)\n\
         \x20 --nice N             (serve) lower the process priority (0..=19,\n\
         \x20                        default 10) so the display loop runs as\n\
         \x20                        low-priority on embedded systems\n\
         \x20 --syslog FILE        syslog file for the built-in 'syslog'\n\
         \x20                        page (default: auto-detect\n\
         \x20                        /var/log/syslog or /var/log/messages)\n\
         \x20 --version            print version and exit\n\
         \x20 -h, --help           this text\n\
         \n\
         Settings are optionally read from 'kuksa-oled-display.yaml' in\n\
         the working directory; command-line flags take precedence.\n\
         Page layouts come from 'pages.yaml' (built-in 'kuksa' and\n\
         'system' pages when it is absent).\n",
        env!("CARGO_PKG_VERSION")
    );
}

fn main() {
    match parse_args() {
        ParseResult::Help => {
            print_help();
            std::process::exit(0);
        }
        ParseResult::Version => {
            println!("kuksa-oled-display {}", env!("CARGO_PKG_VERSION"));
            std::process::exit(0);
        }
        ParseResult::Cli(raw) => {
            let cfg = match config::load() {
                Ok(cfg) => cfg,
                Err(e) => {
                    eprintln!("error: {}", e);
                    std::process::exit(2);
                }
            };
            let cli = match resolve(&raw, &cfg) {
                Ok(cli) => cli,
                Err(e) => {
                    eprintln!("error: {} (try --help)", e);
                    std::process::exit(2);
                }
            };
            log::set_level(cli.log_level);
            log_info!("kuksa-oled-display v{}", env!("CARGO_PKG_VERSION"));
            match cli.command {
                Command::Serve => cmd_serve(&cli),
                Command::Check => std::process::exit(cmd_check(&cli)),
                Command::Dump => cmd_dump(&cli),
                Command::Signals => std::process::exit(cmd_signals(&cli)),
                Command::Once => cmd_once(&cli),
                Command::Clear => cmd_clear(&cli),
            }
        }
    }
}

/// Panel geometry and text layout from the command line.
fn display(cli: &Cli) -> Display {
    Display {
        width: cli.oled_width,
        height: cli.oled_height,
        line_spacing: cli.line_spacing,
        margin_top: cli.margin_top,
        margin_left: cli.margin_left,
    }
}

/// Open the I2C bus and initialize the SSD1306 panel.
///
/// Missing or broken hardware is a runtime condition, not a bug: the
/// process exits with code 1 and a clear error instead of panicking.
fn open_panel(cli: &Cli) -> Ssd1306<I2cBus> {
    let bus = match I2cBus::open(cli.bus) {
        Ok(bus) => bus,
        Err(e) => {
            log_error!(
                "cannot open /dev/i2c-{}: {} (use 'dump' or '--renderer console' without hardware)",
                cli.bus,
                e
            );
            std::process::exit(1);
        }
    };
    let d = display(cli);
    match Ssd1306::new(bus, cli.oled_addr, d.width, d.height) {
        Ok(panel) => panel,
        Err(e) => {
            log_error!("SSD1306 init failed: {}", e);
            std::process::exit(1);
        }
    }
}

/// Load `pages.yaml` (or the built-in defaults); exit on a malformed file.
fn load_pages() -> PageSet {
    pages::PageSet::load().unwrap_or_else(|e| {
        eprintln!("error: {}", e);
        std::process::exit(2);
    })
}

/// Exit unless `name` is a configured page.
fn check_page(pages: &PageSet, name: Option<&String>) {
    if let Some(name) = name {
        if !pages.has(name) {
            eprintln!(
                "error: unknown page '{}' (see {} or --help)",
                name,
                pages::PAGES_FILE
            );
            std::process::exit(2);
        }
    }
}

/// Spawn the background broker client (watching the paths the page
/// templates reference) and return its shared state.
fn spawn_broker(cli: &Cli, pages: &PageSet) -> BrokerState {
    let state = BrokerState::new();
    state.set_watch(pages.watched_paths());
    // Full-catalog subscription (and update-rate counting) is only
    // worth its traffic while a page actually shows ${rate}.
    state.set_rate_counting(pages.uses_rate());
    broker::spawn(state.clone(), cli.broker.clone(), cli.token.clone());
    state
}

/// Wait until the broker reports a connection (bounded), then take a
/// snapshot one second later so the update rate shows a real value.
fn broker_snapshot(state: &BrokerState) -> (broker::State, u64) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && !state.snapshot().connected {
        std::thread::sleep(Duration::from_millis(50));
    }
    let first = state.snapshot();
    std::thread::sleep(Duration::from_secs(1));
    let second = state.snapshot();
    let rate = second.updates.wrapping_sub(first.updates);
    (second, rate)
}

/// Load the configured font: a runtime TTF file, a built-in font by
/// name, or the compiled-in default.
fn load_font(cli: &Cli) -> Font {
    let size = cli.font_size;
    let font = match (&cli.font_name, &cli.font_file) {
        (Some(name), None) => fonts::built_in_font(name, size),
        (None, Some(path)) => Font::from_path(Path::new(path), size),
        (None, None) => fonts::built_in_font(fonts::DEFAULT_FONT_NAME, size),
        (Some(_), Some(_)) => unreachable!("mutually exclusive, validated in resolve"),
    };
    match font {
        Ok(font) => font,
        Err(e) => {
            log_error!("cannot load font: {}", e);
            std::process::exit(1);
        }
    }
}

/// Human-readable description of the active font (built-in name or
/// file path); shared by `check` and the startup log.
fn font_description(cli: &Cli) -> String {
    match (&cli.font_name, &cli.font_file) {
        (Some(name), _) => format!("built-in '{}'", name),
        (None, Some(path)) => path.clone(),
        (None, None) => format!("built-in '{}' (default)", fonts::DEFAULT_FONT_NAME),
    }
}

/// Log the configured OLED panel and the active font at info level so a
/// headless run shows what is actually being driven: bus/address and
/// pixel dimensions for the panel, then font name/height and how many
/// text lines and pixels of width fit without clipping.
fn log_panel_info(cli: &Cli, d: &Display, font: &Font) {
    log_info!(
        "oled: SSD1306 at 0x{:02x} on /dev/i2c-{}, {}x{} px",
        cli.oled_addr,
        cli.bus,
        d.width,
        d.height
    );
    let rows = render::text_rows(d, font);
    let text_width_px = d.width.saturating_sub(d.margin_left);
    log_info!(
        "font: {} ({} px high), {} text lines, {} px text width",
        font_description(cli),
        font.text_height(),
        rows,
        text_width_px
    );
}

/// Debug panel that prints frames as ASCII art instead of driving a
/// display — for workstations without I2C/OLED hardware.
struct ConsolePanel;

impl Panel for ConsolePanel {
    fn write_frame(&self, frame: &Framebuffer) -> io::Result<()> {
        print!("{}", frame.to_ascii());
        Ok(())
    }
    fn clear(&self) -> io::Result<()> {
        println!();
        Ok(())
    }
}

/// Panel that records frames in memory and writes them as an animated
/// GIF when rendering stops — for visual inspection without hardware.
struct GifPanel {
    path: PathBuf,
    frames: RefCell<Vec<Framebuffer>>,
    /// Per-frame delay in units of 10 ms.
    delay_cs: u16,
    /// Upper bound on recorded frames.
    max_frames: usize,
}

impl GifPanel {
    fn new(path: PathBuf, delay_cs: u16, max_frames: usize) -> Self {
        Self {
            path,
            frames: RefCell::new(Vec::new()),
            delay_cs,
            max_frames,
        }
    }

    /// Encode the recorded frames and write the GIF file.
    fn write(&self) {
        let frames = self.frames.borrow();
        match render::to_gif(&frames, self.delay_cs) {
            Ok(data) => match std::fs::write(&self.path, data) {
                Ok(()) => eprintln!("wrote {} ({} frames)", self.path.display(), frames.len()),
                Err(e) => eprintln!("cannot write {}: {}", self.path.display(), e),
            },
            Err(e) => eprintln!("GIF encoding failed: {}", e),
        }
    }
}

impl Panel for GifPanel {
    fn write_frame(&self, frame: &Framebuffer) -> io::Result<()> {
        let mut frames = self.frames.borrow_mut();
        if frames.len() < self.max_frames {
            frames.push(frame.clone());
        }
        Ok(())
    }
    fn clear(&self) -> io::Result<()> {
        Ok(())
    }
}

/// Lower the process priority (best effort) so the display loop yields
/// CPU to other workloads on shared or embedded systems.  Only ever
/// lowers the priority; failures are non-fatal.
fn lower_priority(nice: i64) {
    if nice == 0 {
        return;
    }
    let rc = unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, nice as libc::c_int) };
    if rc < 0 {
        log_warn!(
            "cannot lower process priority to nice {}: {} (continuing)",
            nice,
            io::Error::last_os_error()
        );
    } else {
        log_debug!("process priority lowered to nice {}", nice);
    }
}

/// `serve`: render pages on the OLED until SIGINT/SIGTERM.
fn cmd_serve(cli: &Cli) {
    install_signal_handlers();
    lower_priority(cli.nice);
    let pages = load_pages();
    check_page(&pages, cli.page.as_ref());
    // Rotation order: the `--pages` list (CLI) wins over the pages.yaml
    // `order` list / the default; every name must be a known page.
    let rotation: Vec<String> = match &cli.pages {
        Some(list) => {
            for name in list {
                if !pages.has(name) {
                    eprintln!(
                        "error: unknown page '{}' in --pages (see {} or --help)",
                        name,
                        pages::PAGES_FILE
                    );
                    std::process::exit(2);
                }
            }
            list.clone()
        }
        None => pages.names().to_vec(),
    };
    let state = spawn_broker(cli, &pages);
    let syslog_state = syslog::State::new();
    syslog::spawn(syslog_state.clone(), cli.syslog.clone());
    let font = load_font(cli);
    let d = display(cli);
    log_panel_info(cli, &d, &font);
    let ctx = RenderCtx {
        display: &d,
        font: &font,
        interval: Duration::from_secs_f64(cli.interval),
        page_secs: cli.page_secs,
        pinned: cli.page.clone(),
        pages: &pages,
        rotation,
        syslog: &syslog_state,
        startup_min: STARTUP_MIN,
    };
    match cli.renderer {
        Renderer::Console => render_loop(&state, &ConsolePanel, &ctx, &STOP),
        Renderer::Gif => {
            let path = PathBuf::from(cli.outfile.clone().expect("validated by resolve"));
            // Cap the recording so a long serve run cannot exhaust memory.
            const MAX_GIF_FRAMES: usize = 1000;
            let panel = GifPanel::new(path, (cli.interval * 100.0) as u16, MAX_GIF_FRAMES);
            render_loop(&state, &panel, &ctx, &STOP);
            panel.write();
        }
        Renderer::Oled => {
            let panel = open_panel(cli);
            render_loop(&state, &panel, &ctx, &STOP);
        }
    }
}

/// `check`: validate config, hardware and broker connectivity.
/// Returns the process exit code (0 = everything OK).
fn cmd_check(cli: &Cli) -> i32 {
    let mut ok = true;

    println!("config:");
    println!("  broker:      {}", cli.broker);
    println!(
        "  token:       {}",
        cli.token.as_deref().unwrap_or("(none)")
    );
    println!("  i2c bus:     {}", cli.bus);
    println!("  oled addr:   0x{:02x}", cli.oled_addr);
    println!("  panel:       {}x{}", cli.oled_width, cli.oled_height);
    println!(
        "  font:        {} ({:.1}px)",
        font_description(cli),
        cli.font_size
    );
    println!("  interval:    {:.1}s", cli.interval);
    println!("  page secs:   {:.1}", cli.page_secs);
    println!(
        "  syslog:      {}",
        cli.syslog.as_deref().unwrap_or("(auto-detect)")
    );

    print!("hardware:    ");
    let d = display(cli);
    match I2cBus::open(cli.bus).and_then(|bus| Ssd1306::new(bus, cli.oled_addr, d.width, d.height))
    {
        Ok(_) => println!(
            "OK (SSD1306 at 0x{:02x} on /dev/i2c-{})",
            cli.oled_addr, cli.bus
        ),
        Err(e) => {
            println!("FAIL ({})", e);
            ok = false;
        }
    }

    print!("broker:      ");
    match broker::fetch_catalog(&cli.broker, cli.token.as_deref(), Duration::from_secs(3)) {
        Ok(info) => println!(
            "OK ({} {}, {} signals)",
            info.server_name,
            info.server_version,
            info.paths.len()
        ),
        Err(e) => {
            println!("FAIL ({})", e);
            ok = false;
        }
    }

    if ok {
        println!("all checks passed");
        0
    } else {
        println!("checks failed");
        1
    }
}

/// `dump`: render one page and write it to `--outfile` (PPM or PNG).
fn cmd_dump(cli: &Cli) {
    let path = cli.outfile.clone().expect("validated by parse");
    let pages = load_pages();
    check_page(&pages, cli.page.as_ref());
    let page = cli
        .page
        .clone()
        .unwrap_or_else(|| pages.names().first().cloned().expect("page configured"));
    let font = load_font(cli);
    let frame = if page == syslog::PAGE_NAME {
        // No databroker needed: give the log tailer a moment to read
        // the newest line, then render the page.
        let syslog_state = syslog::State::new();
        syslog::spawn(syslog_state.clone(), cli.syslog.clone());
        std::thread::sleep(Duration::from_millis(300));
        render(
            &syslog::frame(&syslog_state, &display(cli), &font),
            &display(cli),
            &font,
        )
    } else {
        let state = spawn_broker(cli, &pages);
        let (snapshot, rate) = broker_snapshot(&state);
        render(
            &pages::frame(&page, &snapshot, rate, true, &pages),
            &display(cli),
            &font,
        )
    };
    // Format follows the file extension: .png writes PNG, anything else
    // the raw PPM format.
    let is_png = Path::new(&path)
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    let data = if is_png {
        frame.to_png()
    } else {
        frame.to_ppm()
    };
    if let Err(e) = std::fs::write(&path, data) {
        log_error!("cannot write {}: {}", path, e);
        std::process::exit(1);
    }
    eprintln!("wrote {} (page {})", path, page);
}

/// `signals`: list all VSS signal paths from the databroker catalog.
fn cmd_signals(cli: &Cli) -> i32 {
    match broker::fetch_catalog(&cli.broker, cli.token.as_deref(), Duration::from_secs(10)) {
        Ok(info) => {
            for path in info.paths {
                println!("{}", path);
            }
            0
        }
        Err(e) => {
            eprintln!("error: cannot list signals: {}", e);
            1
        }
    }
}

/// `once`: render a single page or static text and exit.
fn cmd_once(cli: &Cli) {
    let font = load_font(cli);
    let frame = match &cli.text {
        Some(text) => pages::text_frame(text),
        None => {
            let pages = load_pages();
            let page = cli.page.clone().expect("validated by resolve");
            check_page(&pages, Some(&page));
            if page == syslog::PAGE_NAME {
                // No databroker needed: give the log tailer a moment to
                // read the newest line.
                let syslog_state = syslog::State::new();
                syslog::spawn(syslog_state.clone(), cli.syslog.clone());
                std::thread::sleep(Duration::from_millis(300));
                syslog::frame(&syslog_state, &display(cli), &font)
            } else {
                let state = spawn_broker(cli, &pages);
                let (snapshot, rate) = broker_snapshot(&state);
                pages::frame(&page, &snapshot, rate, true, &pages)
            }
        }
    };
    let framebuffer = render(&frame, &display(cli), &font);
    if cli.renderer == Renderer::Gif {
        let path = PathBuf::from(cli.outfile.clone().expect("validated by resolve"));
        let data = match render::to_gif(&[framebuffer], 10) {
            Ok(data) => data,
            Err(e) => {
                log_error!("GIF encoding failed: {}", e);
                std::process::exit(1);
            }
        };
        if let Err(e) = std::fs::write(&path, data) {
            log_error!("cannot write {}: {}", path.display(), e);
            std::process::exit(1);
        }
        eprintln!("wrote {} (1 frame)", path.display());
        return;
    }
    if cli.renderer == Renderer::Console {
        // The ASCII art goes to stdout; the source text lines are debug
        // logs so scripts can assert on the rendered content without
        // polluting a redirected stdout.
        for line in &frame.lines {
            log_debug!("{}", line.text());
        }
        println!("{}", framebuffer.to_ascii());
        return;
    }
    let panel = open_panel(cli);
    if let Err(e) = Ssd1306::write_frame(&panel, &framebuffer.bytes) {
        eprintln!("OLED write failed: {}", e);
    }
}

/// `clear`: turn all OLED pixels off and exit.
fn cmd_clear(cli: &Cli) {
    let panel = open_panel(cli);
    if let Err(e) = Ssd1306::clear(&panel) {
        eprintln!("OLED clear failed: {}", e);
    }
}

/// Anything that can display a frame (real panel or mock in tests).
pub trait Panel {
    fn write_frame(&self, frame: &Framebuffer) -> io::Result<()>;
    fn clear(&self) -> io::Result<()>;
}

impl Panel for Ssd1306<I2cBus> {
    fn write_frame(&self, frame: &Framebuffer) -> io::Result<()> {
        Ssd1306::write_frame(self, &frame.bytes)
    }
    fn clear(&self) -> io::Result<()> {
        Ssd1306::clear(self)
    }
}

/// Tick rate of the animated phases (startup, reconnect, the "Connected!"
/// flash) — 50 Hz, the smoothest rate the small panel can show usefully.
const FAST_TICK: Duration = Duration::from_millis(20);

/// Shortest time the startup page is shown, even when the broker is
/// already reachable (the animation needs a moment to be seen).
const STARTUP_MIN: Duration = Duration::from_secs(2);

/// "Connected!" flash after a successful reconnect.
const FLASH_SECS: Duration = Duration::from_secs(1);

/// Which phase of the lifecycle the render loop is in.
#[derive(PartialEq)]
enum Phase {
    /// Intro page until first data — at least `STARTUP_MIN`.
    Startup,
    /// Regular page rotation (content pages).
    Content,
    /// Connection lost after the first successful connect.
    Reconnect,
    /// Brief "Connected!" flash after a reconnect.
    Flash,
}

/// Static render configuration for the loop.
struct RenderCtx<'a> {
    display: &'a Display,
    font: &'a Font,
    interval: Duration,
    /// Page rotation period in seconds (0 disables rotation).
    page_secs: f64,
    /// Pinned page (None: rotate).
    pinned: Option<String>,
    /// Page configuration (names, templates, parameters).
    pages: &'a PageSet,
    /// Page names to rotate through, in order (the `--pages` override or
    /// the pages.yaml `order`/default).
    rotation: Vec<String>,
    /// Newest syslog entry for the built-in "syslog" page.
    syslog: &'a syslog::State,
    /// Shortest startup page duration (0 in tests).
    startup_min: Duration,
}

/// Render loop: lifecycle phases (startup, content, reconnect, the
/// "Connected!" flash), page rotation, writes frames until `stop` is
/// set, shows a brief shutdown page, then clears the panel.
fn render_loop<P: Panel>(state: &BrokerState, panel: &P, ctx: &RenderCtx, stop: &AtomicBool) {
    // Updates seen since the previous content frame — the per-second
    // rate shown by `${rate}`.
    let mut last_updates = 0u64;
    let mut frame_no = 0u64;
    let names = &ctx.rotation;
    let mut page_idx = ctx
        .pinned
        .as_ref()
        .and_then(|p| names.iter().position(|n| n == p))
        .unwrap_or(0);
    let mut page_start = Instant::now();
    let start = Instant::now();
    let mut phase = Phase::Startup;
    // Outage stats of the current disconnect, captured while the
    // reconnect page is shown; the flash uses the last values.
    let mut lost_since: Option<Instant> = None;
    let mut lost_capture: Option<(u64, u64)> = None;
    let mut flash_until = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        let snapshot = state.snapshot();

        // --- lifecycle phase machine -------------------------------
        match phase {
            Phase::Startup => {
                if snapshot.connected && start.elapsed() >= ctx.startup_min {
                    phase = Phase::Content;
                    page_start = now;
                }
            }
            Phase::Content => {
                if snapshot.ever_connected && !snapshot.connected {
                    lost_since = Some(now);
                    lost_capture = None;
                    phase = Phase::Reconnect;
                } else if ctx.pinned.is_none()
                    && ctx.page_secs > 0.0
                    && page_start.elapsed().as_secs_f64() >= ctx.page_secs
                {
                    page_idx = (page_idx + 1) % names.len();
                    page_start = now;
                }
            }
            Phase::Reconnect => {
                // Remember the outage while it lasts (the broker resets
                // the counters on reconnect, so capture them here).
                if let Some(since) = lost_since {
                    lost_capture = Some((since.elapsed().as_secs(), snapshot.retries));
                }
                if snapshot.connected {
                    flash_until = now + FLASH_SECS;
                    phase = Phase::Flash;
                }
            }
            Phase::Flash => {
                if now >= flash_until {
                    phase = Phase::Content;
                    page_start = now;
                }
            }
        }

        // --- build + write the frame -------------------------------
        let frame = match phase {
            Phase::Startup => {
                let rows = render::text_rows(ctx.display, ctx.font);
                let status = if snapshot.connected {
                    "Connected!".to_string()
                } else if snapshot.retries == 0 {
                    "Connecting...".to_string()
                } else {
                    format!("Error: Retry #{}", snapshot.retries)
                };
                // ~5 Hz logo animation within the 50 Hz tick.
                let phase_idx = (frame_no / 10) as usize;
                render(
                    &pages::startup_frame(&status, phase_idx, rows),
                    ctx.display,
                    ctx.font,
                )
            }
            Phase::Reconnect | Phase::Flash => {
                let (lost, retries) = lost_capture.unwrap_or((0, snapshot.retries));
                render(
                    &pages::reconnect_frame(lost, retries, phase == Phase::Flash),
                    ctx.display,
                    ctx.font,
                )
            }
            Phase::Content => {
                let name = &names[page_idx];
                if name == syslog::PAGE_NAME {
                    render(
                        &syslog::frame(ctx.syslog, ctx.display, ctx.font),
                        ctx.display,
                        ctx.font,
                    )
                } else {
                    let rate = snapshot.updates.wrapping_sub(last_updates);
                    last_updates = snapshot.updates;
                    // The status icon blinks every other frame.
                    let blink = frame_no.is_multiple_of(2);
                    render(
                        &pages::frame(name, &snapshot, rate, blink, ctx.pages),
                        ctx.display,
                        ctx.font,
                    )
                }
            }
        };
        frame_no += 1;
        if let Err(e) = panel.write_frame(&frame) {
            eprintln!("OLED write failed: {}", e);
        }

        // Animated phases tick fast, content pages follow the interval.
        let tick = match phase {
            Phase::Startup | Phase::Reconnect | Phase::Flash => FAST_TICK,
            Phase::Content => ctx.interval,
        };
        // Sleep in small slices so SIGINT stays responsive.
        let slice = tick.min(Duration::from_millis(50));
        let mut waited = Duration::ZERO;
        while waited < tick && !stop.load(Ordering::Relaxed) {
            std::thread::sleep(slice);
            waited += slice;
        }
    }

    // Shutdown page: a brief "Shutting down..." status before the
    // normal handler clears the panel (bounded, so shutdown stays fast).
    let rows = render::text_rows(ctx.display, ctx.font);
    let frame = render(&pages::shutdown_frame(rows), ctx.display, ctx.font);
    let _ = panel.write_frame(&frame);
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }

    // Clear the panel on the way out (best effort).
    let _ = panel.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::OnceLock;

    fn parse_ok(list: &[&str]) -> RawCli {
        match parse(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
            Ok(ParseResult::Cli(cli)) => cli,
            Ok(other) => panic!("expected Cli, got {:?}", other),
            Err(msg) => panic!("unexpected error: {}", msg),
        }
    }

    /// Parse and resolve against the compiled defaults.
    fn resolved(list: &[&str]) -> Cli {
        let raw = parse_ok(list);
        resolve(&raw, &config::Config::default()).expect("valid command line")
    }

    /// True when parsing *and* resolving fails.
    #[test]
    fn margin_flags_and_defaults() {
        let cli = resolved(&["once", "--text", "x"]);
        assert_eq!((cli.margin_top, cli.margin_left), (0, 0));
        let cli = resolved(&[
            "once",
            "--text",
            "x",
            "--margin-top",
            "2",
            "--margin-left",
            "3",
        ]);
        assert_eq!((cli.margin_top, cli.margin_left), (2, 3));
        assert!(resolved_err(&["once", "--text", "x", "--margin-top", "64"]));
        assert!(resolved_err(&[
            "once",
            "--text",
            "x",
            "--margin-left",
            "128"
        ]));
    }

    #[test]
    fn text_flag_is_repeatable() {
        let raw = parse_ok(&["once", "--text", "one", "--text", "two"]);
        let cli = resolve(&raw, &config::Config::default()).expect("valid");
        assert_eq!(cli.text.as_deref(), Some("one\ntwo"));
        // A single --text keeps its value verbatim (the renderer splits
        // the two-character escape at frame time).
        let cli = resolve(
            &parse_ok(&["once", "--text", "one\\ntwo"]),
            &config::Config::default(),
        )
        .expect("valid");
        assert_eq!(cli.text.as_deref(), Some("one\\ntwo"));
    }

    #[test]
    fn nice_flag_and_default() {
        // Default: lower the serve loop's priority (embedded-friendly).
        let cli = resolved(&["serve"]);
        assert_eq!(cli.nice, 10);
        let cli = resolved(&["serve", "--nice", "3"]);
        assert_eq!(cli.nice, 3);
        // Out-of-range values are rejected (only lowering is allowed).
        assert!(resolved_err(&["serve", "--nice", "25"]));
        assert!(resolved_err(&["serve", "--nice", "-1"]));
    }

    #[test]
    fn pages_flag_rotation_order() {
        // Absent: no explicit rotation order (pages.yaml/default wins).
        assert_eq!(resolved(&["serve"]).pages, None);
        // Comma-separated list, trimmed and split into names.
        let cli = resolved(&["serve", "--pages", "kuksa, system ,overview"]);
        assert_eq!(
            cli.pages,
            Some(vec![
                "kuksa".to_string(),
                "system".to_string(),
                "overview".to_string()
            ])
        );
        // A single page is fine.
        assert_eq!(
            resolved(&["serve", "--pages", "kuksa"]).pages,
            Some(vec!["kuksa".to_string()])
        );
    }

    #[test]
    fn pages_flag_validation() {
        // Only serve rotates pages.
        assert!(resolved_err(&["once", "--text", "x", "--pages", "kuksa"]));
        assert!(resolved_err(&[
            "dump",
            "--outfile",
            "x.ppm",
            "--pages",
            "kuksa"
        ]));
        // An empty / whitespace-only list is rejected.
        assert!(resolved_err(&["serve", "--pages", ""]));
        assert!(resolved_err(&["serve", "--pages", " , "]));
    }

    #[test]
    fn log_level_flag_and_default() {
        let cli = resolved(&["once", "--text", "x"]);
        assert_eq!(cli.log_level, log::Level::Info);
        let cli = resolved(&["once", "--text", "x", "--log", "debug"]);
        assert_eq!(cli.log_level, log::Level::Debug);
        assert!(resolved_err(&["once", "--text", "x", "--log", "verbose"]));
    }

    fn resolved_err(list: &[&str]) -> bool {
        match parse(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>()) {
            Ok(ParseResult::Cli(raw)) => resolve(&raw, &config::Config::default()).is_err(),
            _ => true,
        }
    }

    fn args(list: &[&str]) -> Result<ParseResult, String> {
        parse(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn no_command_is_help() {
        assert_eq!(args(&[]), Ok(ParseResult::Help));
        assert_eq!(args(&["--broker", "x"]), Ok(ParseResult::Help));
    }

    #[test]
    fn help_and_version() {
        assert_eq!(args(&["--help"]), Ok(ParseResult::Help));
        assert_eq!(args(&["-h"]), Ok(ParseResult::Help));
        assert_eq!(args(&["--version"]), Ok(ParseResult::Version));
        assert_eq!(args(&["-V"]), Ok(ParseResult::Version));
    }

    #[test]
    fn defaults() {
        let raw = parse_ok(&["serve"]);
        assert_eq!(raw.command, Command::Serve);
        // Nothing set on the CLI: all flags stay None.
        assert_eq!(raw.broker, None);
        assert_eq!(raw.bus, None);
        let a = resolved(&["serve"]);
        assert_eq!(a.bus, 1);
        assert_eq!(a.oled_addr, kuksa_oled_display::oled::DEFAULT_OLED_ADDR);
        assert_eq!(a.interval, 1.0);
        assert_eq!(a.broker, kuksa_oled_display::pages::DEFAULT_BROKER);
        assert_eq!(a.page_secs, 5.0);
        assert_eq!(a.page, None);
    }

    #[test]
    fn all_options() {
        let a = resolved(&[
            "serve",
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
            "--syslog",
            "/var/log/custom.log",
        ]);
        assert_eq!(a.bus, 3);
        assert_eq!(a.oled_addr, 0x3d);
        assert_eq!(a.interval, 2.5);
        assert_eq!(a.broker, "http://10.0.0.5:8090"); // scheme added
        assert_eq!(a.token.as_deref(), Some("jwt.txt"));
        assert_eq!(a.page_secs, 0.0);
        assert_eq!(a.page.as_deref(), Some("system"));
        assert_eq!(a.syslog.as_deref(), Some("/var/log/custom.log"));
    }

    #[test]
    fn cli_overrides_config_file() {
        let cfg = config::Config {
            broker: Some("http://config.example:1234".to_string()),
            oled: config::OledConfig {
                bus: 7,
                ..Default::default()
            },
            ..Default::default()
        };
        // Config values win over compiled defaults...
        let a = resolve(&parse_ok(&["serve"]), &cfg).unwrap();
        assert_eq!(a.broker, "http://config.example:1234");
        assert_eq!(a.bus, 7);
        // ...but CLI flags win over the config file.
        let a = resolve(&parse_ok(&["serve", "--bus", "2"]), &cfg).unwrap();
        assert_eq!(a.bus, 2);
        assert_eq!(a.broker, "http://config.example:1234");
    }

    #[test]
    fn config_page_used_when_cli_absent() {
        let cfg = config::Config {
            page: Some("system".to_string()),
            ..Default::default()
        };
        let a = resolve(&parse_ok(&["once", "--text", "x"]), &cfg).unwrap();
        assert_eq!(a.page.as_deref(), Some("system"));
        // CLI wins over the config file.
        let a = resolve(
            &parse_ok(&["once", "--text", "x", "--page", "custom"]),
            &cfg,
        )
        .unwrap();
        assert_eq!(a.page.as_deref(), Some("custom"));
    }

    #[test]
    fn commands_parse() {
        // Each command gets its required arguments.
        for (argv, cmd) in [
            (vec!["serve"], Command::Serve),
            (vec!["check"], Command::Check),
            (vec!["dump", "--outfile", "x.ppm"], Command::Dump),
            (vec!["signals"], Command::Signals),
            (vec!["once", "--page", "kuksa"], Command::Once),
            (vec!["clear"], Command::Clear),
        ] {
            assert_eq!(parse_ok(&argv).command, cmd);
        }
    }

    #[test]
    fn unknown_command_fails() {
        assert!(parse(&["bogus".to_string()]).is_err());
        assert!(args(&["--nope"]).is_err());
    }

    #[test]
    fn missing_value_fails() {
        assert!(parse(&["serve".to_string(), "--bus".to_string()]).is_err());
    }

    #[test]
    fn page_name_is_free_form() {
        // Page names are only validated against the page configuration
        // at run time, not while parsing.
        let raw = parse_ok(&["once", "--page", "whatever"]);
        assert_eq!(raw.page.as_deref(), Some("whatever"));
    }

    #[test]
    fn invalid_interval_falls_back_to_default() {
        // Invalid values are ignored on the CLI and fall back to the
        // config/compiled default.
        assert_eq!(parse_ok(&["serve", "--interval", "-1"]).interval, None);
        assert_eq!(resolved(&["serve", "--interval", "-1"]).interval, 1.0);
    }

    #[test]
    fn serve_only_options_rejected_elsewhere() {
        assert!(parse(&[
            "once".to_string(),
            "--page".to_string(),
            "kuksa".to_string(),
            "--interval".to_string(),
            "2".to_string()
        ])
        .is_err());
        assert!(parse(&[
            "once".to_string(),
            "--page".to_string(),
            "kuksa".to_string(),
            "--page-secs".to_string(),
            "2".to_string()
        ])
        .is_err());
        assert!(resolved_err(&["signals", "--outfile", "x"]));
    }

    #[test]
    fn renderer_console_and_validation() {
        let a = resolved(&["once", "--page", "kuksa", "--renderer", "console"]);
        assert_eq!(a.renderer, Renderer::Console);
        let d = resolved(&["serve", "--renderer", "oled"]);
        assert_eq!(d.renderer, Renderer::Oled);
        // console is rejected for commands that drive no display loop
        assert!(resolved_err(&[
            "dump",
            "--outfile",
            "x.ppm",
            "--renderer",
            "console"
        ]));
        // unknown renderer names are rejected
        assert!(resolved_err(&["serve", "--renderer", "vga"]));
    }

    #[test]
    fn renderer_gif_validation() {
        // gif needs --outfile, for serve and once alike
        let a = resolved(&[
            "once",
            "--text",
            "hi",
            "--renderer",
            "gif",
            "--outfile",
            "x.gif",
        ]);
        assert_eq!(a.renderer, Renderer::Gif);
        assert!(
            resolved(&["serve", "--renderer", "gif", "--outfile", "x.gif"]).renderer
                == Renderer::Gif
        );
        assert!(resolved_err(&["once", "--text", "hi", "--renderer", "gif"]));
        assert!(resolved_err(&["serve", "--renderer", "gif"]));
        // gif is rejected where no render loop runs
        assert!(resolved_err(&[
            "dump",
            "--outfile",
            "x.gif",
            "--renderer",
            "gif"
        ]));
        // --outfile is invalid outside dump / gif
        assert!(resolved_err(&["serve", "--outfile", "x"]));
        assert!(resolved_err(&["clear", "--outfile", "x"]));
    }

    #[test]
    fn gif_panel_records_up_to_the_cap_and_writes_a_gif() {
        let dir = std::env::temp_dir().join("kuksa-oled-gifpanel-test");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("panel.gif");
        let panel = GifPanel::new(path.clone(), 5, 3);
        let fb = Framebuffer::new(&Display::default());
        // More writes than the cap: only the cap is recorded.
        for _ in 0..7 {
            panel.write_frame(&fb).unwrap();
        }
        panel.write();

        let data = std::fs::read(&path).unwrap();
        assert!(data.starts_with(b"GIF89a"));
        let mut dec = gif::Decoder::new(std::io::Cursor::new(data)).expect("gif info");
        let mut frames = 0;
        while dec.read_next_frame().expect("frame").is_some() {
            frames += 1;
        }
        assert_eq!(frames, 3);
        std::fs::remove_file(&path).ok();
        std::fs::remove_dir(&dir).ok();
    }

    #[test]
    fn once_requires_page_or_text() {
        // Validation happens after merging with the config file.
        assert!(resolve(&parse_ok(&["once"]), &config::Config::default()).is_err());
        assert!(resolve(
            &parse_ok(&["once", "--page", "kuksa"]),
            &config::Config::default()
        )
        .is_ok());
        assert!(resolve(
            &parse_ok(&["once", "--text", "hi"]),
            &config::Config::default()
        )
        .is_ok());
    }

    #[test]
    fn dump_requires_outfile() {
        assert!(resolve(&parse_ok(&["dump"]), &config::Config::default()).is_err());
        assert!(resolve(
            &parse_ok(&["dump", "--outfile", "x.ppm"]),
            &config::Config::default()
        )
        .is_ok());
    }

    #[test]
    fn broker_uri_kept() {
        let a = resolved(&["serve", "--broker", "https://broker.example:443"]);
        assert_eq!(a.broker, "https://broker.example:443");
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
    fn render_loop_stops_on_flag() {
        let panel = MockPanel::default();
        // Interval long enough that only the stop flag can end the loop.
        let frames = run_for(panel, 0.0, None, Duration::from_millis(20));
        assert!(!frames.is_empty(), "expected at least one frame");
    }

    /// Render the frame the loop would produce for `page` in blink phase.
    fn test_font() -> &'static Font {
        static FONT: OnceLock<Font> = OnceLock::new();
        FONT.get_or_init(|| Font::default_font().expect("bundled font"))
    }

    fn expected(state: &BrokerState, page: &str, frame_no: u64) -> Framebuffer {
        let blink = frame_no.is_multiple_of(2);
        let font = test_font();
        let pages = PageSet::load().expect("built-in defaults load");
        render(
            &pages::frame(page, &state.snapshot(), 0, blink, &pages),
            &Display::default(),
            font,
        )
    }

    /// Run the loop for ~200 ms, then stop it via the flag.  Returns the
    /// content frames only — the trailing one-shot shutdown page is
    /// dropped (it has its own test).
    fn run_for(
        panel: MockPanel,
        page_secs: f64,
        pinned: Option<String>,
        interval: Duration,
    ) -> Vec<Framebuffer> {
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            s.store(true, Ordering::Relaxed);
        });
        let display = Display::default();
        let pages = PageSet::load().expect("built-in defaults load");
        let syslog_state = syslog::State::new();
        let ctx = RenderCtx {
            display: &display,
            font: test_font(),
            interval,
            page_secs,
            pinned,
            pages: &pages,
            rotation: pages.names().to_vec(),
            syslog: &syslog_state,
            startup_min: Duration::ZERO,
        };
        let broker = broker_state();
        render_loop(&broker, &panel, &ctx, &stop);
        let mut frames = std::mem::take(&mut *panel.frames.lock().unwrap());
        frames.pop(); // the one-shot shutdown page
        frames
    }

    /// Build a `RenderCtx` for lifecycle tests (no content rotation).
    fn lifecycle_ctx<'a>(
        display: &'a Display,
        pages: &'a PageSet,
        syslog: &'a syslog::State,
        interval: Duration,
    ) -> RenderCtx<'a> {
        RenderCtx {
            display,
            font: test_font(),
            interval,
            page_secs: 0.0,
            pinned: None,
            pages,
            rotation: pages.names().to_vec(),
            syslog,
            startup_min: Duration::ZERO,
        }
    }

    #[test]
    fn render_loop_rotation_disabled_keeps_kuksa() {
        // page_secs = 0 disables rotation: all frames are the Kuksa page.
        let frames = run_for(MockPanel::default(), 0.0, None, Duration::ZERO);
        assert!(frames.len() >= 2, "expected several frames");
        let state = broker_state();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f, &expected(&state, "kuksa", i as u64));
        }
    }

    #[test]
    fn render_loop_follows_custom_rotation() {
        // A rotation list of a single page renders only that page: the
        // loop follows `ctx.rotation` (the `--pages` override), not
        // `pages.names()`.
        let panel = MockPanel::default();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            s.store(true, Ordering::Relaxed);
        });
        let display = Display::default();
        let pages = PageSet::load().expect("built-in defaults load");
        let syslog_state = syslog::State::new();
        let ctx = RenderCtx {
            display: &display,
            font: test_font(),
            interval: Duration::from_millis(1),
            page_secs: 0.0,
            pinned: None,
            pages: &pages,
            rotation: vec!["system".to_string()],
            syslog: &syslog_state,
            startup_min: Duration::ZERO,
        };
        render_loop(&broker_state(), &panel, &ctx, &stop);
        let state = broker_state();
        let frames = panel.frames.lock().unwrap();
        // The trailing shutdown page is excluded.
        let content = &frames[..frames.len().saturating_sub(1)];
        assert!(!content.is_empty());
        for f in content {
            let is_system = (0..2).any(|b| f == &expected(&state, "system", b));
            assert!(is_system, "every frame should be the system page");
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
            let is_kuksa = (0..2).any(|i| f == &expected(&state, "kuksa", i));
            let is_system = (0..2).any(|i| f == &expected(&state, "system", i));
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
            Some("system".to_string()),
            Duration::ZERO,
        );
        let state = broker_state();
        for (i, f) in frames.iter().enumerate() {
            assert_eq!(f, &expected(&state, "system", i as u64), "frame {}", i);
        }
    }

    /// The loop writes a one-shot "Shutting down..." page after the stop
    /// flag, then clears the panel.
    #[test]
    fn render_loop_shows_shutdown_frame_and_clears() {
        let panel = MockPanel::default();
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let s = std::sync::Arc::clone(&stop);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            s.store(true, Ordering::Relaxed);
        });
        let display = Display::default();
        let pages = PageSet::load().expect("built-in defaults load");
        let syslog_state = syslog::State::new();
        let ctx = lifecycle_ctx(&display, &pages, &syslog_state, Duration::ZERO);
        render_loop(&broker_state(), &panel, &ctx, &stop);
        assert!(
            panel.cleared.load(Ordering::Relaxed),
            "panel must be cleared on shutdown"
        );
        let frames = panel.frames.lock().unwrap();
        let last = frames.last().expect("a frame was written");
        let want = render(
            &pages::shutdown_frame(render::text_rows(&display, test_font())),
            &display,
            test_font(),
        );
        assert_eq!(last, &want, "last frame must be the shutdown page");
    }

    /// The broker state exposes the connection-lifecycle counters used
    /// by the startup/reconnect pages.
    #[test]
    fn broker_lifecycle_counters() {
        let bs = BrokerState::new();
        let snap = bs.snapshot();
        assert_eq!(
            (snap.retries, snap.ever_connected, snap.disconnect_unix),
            (0, false, 0)
        );

        bs.add_retry();
        bs.add_retry();
        assert_eq!(bs.snapshot().retries, 2);

        bs.note_connect();
        let snap = bs.snapshot();
        assert!(snap.ever_connected);
        assert_eq!(snap.retries, 0, "retries reset on connect");

        bs.note_disconnect();
        assert!(bs.snapshot().disconnect_unix > 0, "disconnect stamped");

        bs.note_connect();
        let snap = bs.snapshot();
        assert_eq!(snap.retries, 0);
        assert_eq!(snap.disconnect_unix, 0, "disconnect cleared on connect");
    }
}
