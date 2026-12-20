# kuksa-oled-display

![kuksa-oled-display on an RC car](assets/teaser.jpg)

A small Rust client that shows live vehicle data from the
[Eclipse Kuksa](https://github.com/eclipse-kuksa) Databroker on a 128×32
SSD1306 OLED display (I²C).

The program connects to the Kuksa Databroker via the VAL v2 gRPC API,
subscribes to the vehicle signals and renders rotating status pages on
the panel. Page layouts are templates with `${...}` macros, configured
via `pages.yaml`; built-in pages:

- **Kuksa page** — Databroker name/version, VSS signal/actor counts
  and the observed update rate.
- **System page** — low-voltage battery voltage, current and power.

A status icon in the top-right corner indicates the connection state
(check mark while connected, warning triangle otherwise).

Documentation: [User Guide](docs/user-guide.md) |
[Page Configuration](docs/page-configuration.md) |
[Command Reference](docs/commands.md) |
[Architecture](docs/architecture.md) |
[Integration Test](docs/integrationtest.md) |
[Troubleshooting](docs/troubleshooting.md)

## Features

- Lean, dependency-light Rust implementation (tonic/prost gRPC client).
- SSD1306 driver with page addressing; configurable I²C bus and address.
- Runtime TTF rasterization (fontdue): five fonts are compiled into
  the binary as generated Rust source (Spleen 5x8 — the default — plus
  DejaVu Sans, Tom Thumb, Tom Thumb Monospace and X11 5x7, selected
  with `--font-name`), and any other TTF file can be loaded at runtime
  (`--font-file`); the binary needs no font file on the target.
  Bitmap fonts render at their native pixel size; `--font-size` sets
  the em size of scalable fonts.  Text lines start at the first pixel
  and are spaced by `--line-spacing` blank lines; `--margin-top` and
  `--margin-left` add configurable padding (default 0).
- Configurable page templates (`pages.yaml`) with `${...}` variables,
  formatting, defaults and aliases; the broker watch list is derived
  from the templates.
- Static musl cross-build script for aarch64 targets.

## Building

Requires a Rust toolchain and `protoc` (the `kuksa-rust-sdk` dependency
compiles the VAL protos during its build):

```bash
cargo build --release
cargo test
```

Cross-compile a static aarch64 binary into `dist/` using Docker:

```bash
./build-aarch64.sh
```

## Usage

```text

Usage: kuksa-oled-display [OPTIONS] <COMMAND>

Commands:
  serve      run until SIGINT/SIGTERM, rotating pages on the OLED
  check      validate config, hardware and broker connectivity, then exit
  dump       render one page and write it to an image file
  signals    list all VSS signal paths from the databroker catalog
  once       render a single page (--page) or text (--text), then exit
  clear      turn all OLED pixels off, then exit

Options:
  --broker URI         Kuksa Databroker gRPC endpoint
                         (default http://127.0.0.1:55555)
  --token FILE         JWT file sent as the auth-token header
  --bus N              I2C bus for the OLED (default 1)
  --oled-addr 0xADDR   SSD1306 address (default 0x3c)
  --oled-width N       panel width in pixels (default 128)
  --oled-height N      panel height in pixels, multiple of 8
                         (default 32)
  --line-spacing N     blank lines between two text lines
                         (0 disables the gap, default 1)
  --log LEVEL          log level: error, warn, info (default)
                         or debug
  --margin-top N       blank pixel rows above the text
                         (default 0)
  --margin-left N      blank pixel columns left of the
                         text (default 0)
  --page NAME          page to render: a name from 'pages.yaml'
                         (or built-in 'kuksa'/'system'); serve:
                         pin one page, once: required
  --text LINES         (once) render these text lines; repeat
                         the flag for more lines, '\n' splits
  --outfile FILE       (dump) output image file (.ppm or
                         .png by extension); with
                         '--renderer gif' the GIF target
                         (serve/once)
  --font-name NAME      built-in font compiled into the binary:
                         'spleen-5x8' (default), 'tom-thumb',
                         'tom-thumb-monospace' or 'dejavu-sans'
  --font-file PATH       TTF font file loaded at runtime (cannot
                         be combined with --font-name)
  --font-size PX         font size in pixels (em) for scalable
                         fonts; built-in bitmap fonts always
                         render at their native size (default 7.0)
  --renderer NAME      frame output: 'oled' (default),
                         'console' (ASCII art on stdout) or
                         'gif' (animated GIF to --outfile;
                         serve/once only)
  --interval SECS      (serve) refresh interval (default 1.0)
  --page-secs SECS     (serve) page rotation period (default 5.0, 0 = off)
  --version            print version and exit
  -h, --help           this text

Settings are optionally read from 'kuksa-oled-display.yaml' in
the working directory; command-line flags take precedence.
Page layouts come from 'pages.yaml' (built-in 'kuksa' and
'system' pages when it is absent).
```

Running without a command prints the help text.  On exit (SIGINT/SIGTERM)
`serve` clears the panel.  All options can also be set in an optional
`kuksa-oled-display.yaml` config file in the working directory; CLI
flags take precedence.

Without I²C hardware you can still develop and debug: `dump --outfile
frame.png` renders a frame to a PNG (or PPM) file, `once --renderer
console` prints ASCII art, `--renderer gif` records an animated GIF
(reference output in [tests/gifs/](tests/gifs/)), and `signals` lists
all catalog signal paths.

## Deployment

Install the binary and run it as a service. The user needs read/write
access to the I²C device node (typically group `i2c`):

```ini
# /etc/systemd/system/kuksa-oled-display.service
[Unit]
Description=Kuksa OLED status display
After=network-online.target

[Service]
ExecStart=/usr/local/bin/kuksa-oled-display serve --broker http://127.0.0.1:55555
Restart=always
User=<user>
SupplementaryGroups=i2c

[Install]
WantedBy=multi-user.target
```

## Development

```text
src/main.rs      CLI, refresh loop, page layout assembly
src/broker.rs    Kuksa VAL v2 gRPC client (server info, metadata, subscribe)
src/config.rs    optional kuksa-oled-display.yaml config file
src/pages/       page templates (pages.yaml, built-in defaults, ${...})
src/render.rs    frame layout, framebuffer, status icons
src/fonts/       runtime TTF rasterization (fontdue, built-in fonts)
src/i2c.rs       I²C device handle (/dev/i2c-<bus>)
src/oled/        OLED drivers (generic interface + SSD1306)
assets/          bundled fonts (see assets/*.NOTICE)
```

## License

Apache License 2.0 — see [LICENSE](LICENSE).

The bundled fonts are distributed under permissive licenses
compatible with Apache 2.0:

- DejaVu Sans — DejaVu fonts license, see
  [assets/DejaVuSans.NOTICE](assets/DejaVuSans.NOTICE).
- Tom Thumb / Tom Thumb Monospace (Brian Swetland) — CC0 or CC-BY 3.0,
  see [assets/tom-thumb.NOTICE](assets/tom-thumb.NOTICE).
- Spleen 5x8 (Frederic Cambus) — BSD 2-Clause, see
  [assets/spleen-LICENSE](assets/spleen-LICENSE).

All four fonts are compiled into the binary (generated by `build.rs`),
so no font file is needed on the target system.
