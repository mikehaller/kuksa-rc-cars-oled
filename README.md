# kuksa-oled-display

A small Rust client that shows live vehicle data from the
[Eclipse Kuksa](https://github.com/eclipse-kuksa) Databroker on a 128×32
SSD1306 OLED display (I²C).

The program connects to the Kuksa Databroker via the VAL v2 gRPC API,
subscribes to the vehicle signals and renders two rotating status pages on
the panel:

- **Kuksa page** — Databroker name/version, signal-provider version, VSS
  signal/actor counts and the observed update rate.
- **System page** — IP address, power mode, battery voltage, CPU/GPU/RAM/
  disk load and power draw.

A status icon in the top-right corner indicates the connection state
(check mark while connected, warning triangle otherwise).

Documentation: [User Guide](docs/user-guide.md) |
[Architecture](docs/architecture.md)

## Features

- Lean, dependency-light Rust implementation (tonic/prost gRPC client).
- SSD1306 driver with page addressing; configurable I²C bus and address.
- Embedded DejaVu Sans bitmap font — no runtime font dependencies.
- Golden-file tests that verify the renderer pixel-exactly against a
  Pillow reference rendering.
- Static musl cross-build script for aarch64 targets.

## Building

Requires `protoc` (or set `PROTOC`) and a Rust toolchain:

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
kuksa-oled-display [OPTIONS]

  --broker <uri>         Kuksa Databroker endpoint (default: http://127.0.0.1:55555)
  --token <file>         JWT file sent as the auth-token header
  --bus <n>              I²C bus (default: 1)
  --oled-addr <0xaddr>   SSD1306 I²C address (default: 0x3C)
  --interval <secs>      refresh interval in seconds (default: 1.0)
  --once                 render one frame and exit
  --dump <file.ppm>      write one PPM frame instead of using the panel
  --stats <secs>         observe the broker for <secs> and print the state
  --list                 print every signal path from the catalog
  --page-secs <secs>     page rotation period (default 5.0; 0 disables rotation)
  --page <name>          force one page: 'kuksa' or 'system'
  -h, --help             this text
```

On exit (SIGINT/SIGTERM) the panel is cleared.

Without I²C hardware you can still develop and debug: `--dump frame.ppm`
renders a frame to a PPM file and `--stats` prints the broker state to
stdout.

## Deployment

Install the binary and run it as a service. The user needs read/write
access to the I²C device node (typically group `i2c`):

```ini
# /etc/systemd/system/kuksa-oled-display.service
[Unit]
Description=Kuksa OLED status display
After=network-online.target

[Service]
ExecStart=/usr/local/bin/kuksa-oled-display --broker http://127.0.0.1:55555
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
src/render.rs    frame layout, framebuffer, status icons
src/font.rs      font lookup (includes the generated font_data.rs)
src/font_data.rs GENERATED bitmap/advance/kerning table — do not edit
src/i2c.rs       I²C device handle (/dev/i2c-<bus>)
src/oled.rs      SSD1306 driver (init sequence, page addressing)
proto/           vendored Kuksa VAL v2 protos (see proto/NOTICE)
tools/           font extraction + golden-frame generator (needs Pillow)
tests/           golden-file tests (tests/golden/*.ppm)
```

Regenerate the embedded font table and golden frames after font or layout
changes:

```bash
python3 tools/extract_font.py
cargo test
```

## License

Apache License 2.0 — see [LICENSE](LICENSE).

The bundled DejaVu Sans font is distributed under the DejaVu fonts
license (permissive, compatible with Apache 2.0) — see
[assets/NOTICE](assets/NOTICE). The vendored protobuf definitions retain
their original licenses — see [proto/NOTICE](proto/NOTICE).
