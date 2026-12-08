# User Guide

## Hardware

The client drives an SSD1306 OLED panel over I²C (e.g. the common
128×32 0.91" modules at address `0x3C`).  The panel geometry is
configurable (`--oled-width`/`--oled-height`, default 128×32). Requirements:

- Linux with `i2c-dev` enabled (`/dev/i2c-<n>` exists).
- The user running the client needs read/write access to the I²C device
  node (typically membership in group `i2c`).
- A running [Eclipse Kuksa](https://github.com/eclipse-kuksa)
  Databroker with the VAL v2 gRPC API.

Enable I²C on Raspberry-Pi-style boards via `raspi-config` or the
`i2c-dev` kernel module on other distributions.

## Installation

Copy the binary to `/usr/local/bin/kuksa-oled-display` (or your path of
choice) and make it executable. Static musl builds produced by
`build-aarch64.sh` run on any recent aarch64 Linux without additional
dependencies.

## Running

```bash
kuksa-oled-display serve                        # local broker, rotating pages
kuksa-oled-display serve --broker 10.0.0.5:8090 # remote broker
kuksa-oled-display serve --token jwt.txt        # with JWT authentication
```

Running without a command prints the help text.

The program connects to the Databroker, subscribes to all signals and
starts rendering. Two pages rotate every 5 seconds:

### Kuksa page

```text
databroker                       0.7.2   Databroker name/version
signal-provider                  0.1.0   signal provider version
273 VSS Signals 6 Actors                signal/actor counts
VSS Updates                    302/s     observed update rate
```

### System page

```text
IP: 192.0.2.15                        IP address (or "IP: offline")
MODE: MAXN                      12.9V   power mode / battery voltage
CPU  GPU  RAM  DSK  PWR
10%  0%   21%  43%  1.3W               load and power draw
```

The top-right icon shows a check mark while connected and a warning
triangle when the connection is down. While the battery is charging, a
blinking `*` appears on the system page.

## Options

| Option | Default | Description |
|--------|---------|-------------|
| `--broker <uri>` | `http://127.0.0.1:55555` | Databroker gRPC endpoint. |
| `--token <file>` | — | JWT file sent as the `auth-token` header. |
| `--bus <n>` | `1` | I²C bus number (`/dev/i2c-<n>`). |
| `--oled-addr <0xaddr>` | `0x3C` | SSD1306 I²C address. |
| `--oled-width <n>` | `128` | Panel width in pixels. |
| `--oled-height <n>` | `32` | Panel height in pixels (multiple of 8). |
| `--font <file>` | bundled | TTF font file (any TrueType font). |
| `--font-size <px>` | `7.0` | Font size in pixels (em). |
| `--renderer <name>` | `oled` | Output: `oled` or `console` (serve/once). |
| `--page <name>` | — | Page to render: `kuksa` or `system`. |
| `--text <lines>` | — | `once` only: render these text lines (`\n` separates). |
| `--outfile <file>` | — | `dump` only: image file; PNG for `.png`, else PPM. |
| `--interval <secs>` | `1.0` | `serve` only: refresh interval. |
| `--page-secs <secs>` | `5.0` | `serve` only: rotation period; `0` = off. |
| `--version` | — | Print version and exit. |
| `-h`, `--help` | — | Show help. |

## Config file

All options can also be set in an optional `kuksa-oled-display.yaml`
in the working directory.  Anything not set falls back to the
compiled-in defaults, and command-line flags override the file.
Malformed files (unknown fields, bad values) are a hard error.

```yaml
broker: http://127.0.0.1:55555
token: jwt.txt
oled:
  bus: 1
  addr: "0x3c"
  width: 128
  height: 32
font:
  # path: /path/to/MyFont.ttf   # default: bundled DejaVu Sans
  size: 7.0
# renderer: console             # frame output: oled (default) or console
serve:
  interval: 1.0
  page_secs: 5.0
page: kuksa
```

## Commands

| Command | Description |
|---------|-------------|
| `serve` | Run until SIGINT/SIGTERM, rotating pages on the OLED. |
| `check` | Validate config, hardware and broker connectivity. |
| `dump` | Render one page and write it to `--outfile` (PPM or PNG). |
| `signals` | List all VSS signal paths from the databroker catalog. |
| `once` | Render one page (`--page`) or text (`--text`), then exit. |
| `clear` | Turn all OLED pixels off, then exit. |

## Running without hardware

For development on a workstation without an OLED panel:

```bash
cargo run -- dump --outfile frame.ppm   # renders one frame to a PPM image
cargo run -- once --page kuksa --renderer console   # ASCII art on stdout
cargo run -- signals                    # lists all catalog signal paths
cargo run -- check                      # validates config and hardware
```

PPM files can be viewed with most image tools (e.g. `xdg-open`); for
editors and viewers that only know PNG, use a `.png` suffix on
`--outfile` (e.g. `--outfile frame.png`).

## Running as a service

Example systemd unit:

```ini
[Unit]
Description=Kuksa OLED status display
After=network-online.target

[Service]
ExecStart=/usr/local/bin/kuksa-oled-display serve --broker http://127.0.0.1:55555
Restart=always
User=pi
SupplementaryGroups=i2c

[Install]
WantedBy=multi-user.target
```

Enable it with:

```bash
sudo systemctl daemon-reload
sudo systemctl enable --now kuksa-oled-display
```

## Troubleshooting

- `cannot open /dev/i2c-1: Permission denied` — add the user to the
  `i2c` group or run with the appropriate privileges.
- `SSD1306 init failed` — check the wiring, the I²C address
  (`--oled-addr`, scan with `i2cdetect -y 1`) and that I²C is enabled.
- `kuksa-broker: ... — reconnecting` — the Databroker is unreachable;
  check the endpoint (`--broker`), firewall and whether the broker uses
  TLS (the client speaks plain HTTP by default).
- Panel stays dark — lower/raise the contrast in `src/oled-ssd1306.rs` if your
  panel needs a different value.
