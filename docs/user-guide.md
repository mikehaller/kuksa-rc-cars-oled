# User Guide

## Hardware

The client drives a 128×32 SSD1306 OLED panel over I²C (e.g. the common
0.91" modules at address `0x3C`). Requirements:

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
kuksa-oled-display                          # local broker, page 1
kuksa-oled-display --broker 10.0.0.5:8090   # remote broker
kuksa-oled-display --token jwt.txt          # with JWT authentication
```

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
| `--interval <secs>` | `1.0` | Refresh interval. |
| `--page-secs <secs>` | `5.0` | Page rotation period; `0` disables rotation. |
| `--page <name>` | — | Pin one page: `kuksa` or `system`. |
| `--once` | — | Render one frame and exit. |
| `--dump <file.ppm>` | — | Write one PPM frame instead of using the panel. |
| `--stats <secs>` | — | Print the broker state after `<secs>` and exit. |
| `--list` | — | Print every signal path from the catalog. |
| `-h`, `--help` | — | Show help. |

## Running without hardware

For development on a workstation without an OLED panel:

```bash
cargo run -- --dump frame.ppm     # renders one frame to a PPM image
cargo run -- --stats 5            # prints the broker state for 5 seconds
cargo run -- --list               # lists all catalog signal paths
```

PPM files can be viewed with most image tools (e.g. `xdg-open`, or
convert with ImageMagick: `convert frame.ppm frame.png`).

## Running as a service

Example systemd unit:

```ini
[Unit]
Description=Kuksa OLED status display
After=network-online.target

[Service]
ExecStart=/usr/local/bin/kuksa-oled-display --broker http://127.0.0.1:55555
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
- Panel stays dark — lower/raise the contrast in `src/oled.rs` if your
  panel needs a different value.
