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

The program connects to the Databroker, subscribes to the signals the
pages display (all of them, while a page shows the update rate `${rate}`)
and starts rendering. Pages rotate every 5 seconds (`--page-secs`); pin one
page with `--page`. Without a `pages.yaml` (see below), two built-in
pages rotate:

### Built-in pages

**kuksa** — Databroker name/version, VSS signal/actor counts and the
observed update rate:

```text
databroker 0.7.2
273 VSS Signals 6 Actors
VSS Updates                      302/s
```

**system** — low-voltage battery voltage, current and power:

```text
BAT  12.9 V
CUR  3.20 A
PWR  41 W
```

The top-right icon shows a check mark while connected and a warning
triangle when the connection is down.

**syslog** — the newest system log entry (time + unit on line 1, the
message word-wrapped below).  Select it like any other page
(`--page syslog`) and point it at a file with `--syslog <path>` (default:
auto-detect `/var/log/syslog` or `/var/log/messages`).  It always shows
the *latest* entry and updates at most once per second.

### Lifecycle pages

Three pages are shown automatically during the program lifecycle (they
are not selected with `--page`):

- **startup** — an animated intro (logo + "Eclipse Kuksa" + software
  name/version + status) shown until the first Databroker connection,
  but at least two seconds.  The status line tracks the connection
  (`Connecting...`, `Connected!`, `Error: Retry #N`).
- **reconnect** — after the first connection, a dropped link shows how
  long it has been down and how many attempts were made (`Reconnecting...`),
  then a brief `Connected!` before returning to the content pages.
- **shutdown** — a one-shot `Shutting down...` page on SIGINT/SIGTERM,
  just before the panel is cleared.

## Options

| Option | Default | Description |
|--------|---------|-------------|
| `--broker <uri>` | `http://127.0.0.1:55555` | Databroker gRPC endpoint. |
| `--token <file>` | — | JWT file sent as the `auth-token` header. |
| `--bus <n>` | `1` | I²C bus number (`/dev/i2c-<n>`). |
| `--oled-addr <0xaddr>` | `0x3C` | SSD1306 I²C address. |
| `--oled-width <n>` | `128` | Panel width in pixels. |
| `--oled-height <n>` | `32` | Panel height in pixels (multiple of 8). |
| `--font-name <name>` | `spleen-5x8` | Built-in font (compiled in). |
| `--font-file <path>` | — | TTF font file loaded at runtime. |
| `--font-size <px>` | `7.0` | Em size for scalable fonts. |
| `--line-spacing <n>` | `1` | Blank lines between text lines. |
| `--margin-top <n>` | `0` | Blank pixel rows above the text. |
| `--margin-left <n>` | `0` | Blank pixel columns left of the text. |
| `--log <level>` | `info` | Log level: `error`, `warn`, `info`, `debug`. |
| `--nice <n>` | `10` | `serve`: lower process priority (0..=19). |
| `--syslog <path>` | auto | Syslog file for the built-in `syslog` page. |

Built-in fonts: `spleen-5x8` (default), `dejavu-sans`, `tom-thumb`,
`tom-thumb-monospace` and `x11-5x7` — all compiled into the binary, so
no font file is needed on the target.  `--font-name` and `--font-file` are mutually
exclusive.  Bitmap fonts always render at their native pixel size; for
scalable fonts `--font-size` is the em size in pixels.  A text line is
one font-height tall plus `--line-spacing` blank lines, and the first
line starts at pixel (0, 0).
| `--renderer <name>` | `oled` | `oled`, `console` or `gif` (serve/once). |
| `--page <name>` | — | Page to render: a `pages.yaml` name or a built-in one. |
| `--text <lines>` | — | `once` only: render these lines; repeatable. |
| `--outfile <file>` | — | Output file: dump image, or GIF target. |
| `--interval <secs>` | `1.0` | `serve` only: refresh interval. |
| `--page-secs <secs>` | `5.0` | `serve` only: rotation period; `0` = off. |
| `--pages <list>` | — | `serve` only: comma-separated page rotation order. |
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
  # name: spleen-5x8            # built-in font (default: spleen-5x8)
  # file: /path/to/MyFont.ttf   # runtime TTF (not combinable with name)
  size: 7.0                     # em size for scalable fonts
line_spacing: 1                 # blank lines between text lines
margin_top: 0                   # blank pixel rows above the text
margin_left: 0                  # blank pixel columns left of text
# log: debug                    # error, warn, info (default) or debug
# renderer: gif                 # frame output: oled, console or gif
# nice: 10                      # serve process priority (0..=19)
# syslog: /var/log/syslog       # syslog file for the 'syslog' page
serve:
  interval: 1.0
  page_secs: 5.0
page: kuksa
```

## Page configuration

Page layouts live in an optional `pages.yaml` in the working directory;
without it the built-in pages are used. A page is a multi-line template
with `${...}` variables:

```yaml
parameter:
  name: John
  unit: km/h

aliases:
  speed: ${Vehicle.Speed:.0f}

pages:
  greeting: |
    Hello ${name}!
    Current Speed: ${speed} ${unit}
  battery: |
    BAT ${Vehicle.LowVoltageBattery.CurrentVoltage:.1f%--} V
```

By default the pages rotate alphabetically.  An optional `order:` list
picks which pages rotate and in what sequence (a subset is fine — only
the listed pages rotate):

```yaml
order: [battery, greeting]
```

The `serve` command overrides this with `--pages battery,greeting`.

Variable syntax:

| Syntax | Resolves to |
|--------|-------------|
| `${name}` | parameter, alias or built-in variable |
| `${Vehicle.Speed}` | current value of a VSS signal |
| `${Vehicle.Speed[unit]}` | the signal's unit from the catalog |
| `${name:.2f}` | numeric formatting (`.Nf`, `+`, `0`, width) |
| `${name:.2f%n/a}` | default value when nothing is available |

Built-in variables: `broker.name`, `broker.version`, `signals`,
`actors`, `rate` (updates per second) and `connected`.

Values that are not available yet render as blank; paths missing from
the VSS catalog render as `!ERR` (unless a default is given). A literal
dollar sign is written `\$`, a backslash as `\\`.

Only the signals referenced by the templates are kept; unknown page
names are rejected at startup.  The full reference — format grammar,
defaults, aliases, the resolution/error matrix and unsupported
constructs — lives in [page configuration](page-configuration.md).

## Commands

| Command | Description |
|---------|-------------|
| `serve` | Run until SIGINT/SIGTERM, rotating pages on the OLED. |
| `check` | Validate config, hardware and broker connectivity. |
| `dump` | Render one page and write it to `--outfile` (PPM or PNG). |
| `signals` | List all VSS signal paths from the databroker catalog. |
| `once` | Render one page (`--page`) or text (`--text`), then exit. |
| `clear` | Turn all OLED pixels off, then exit. |

### Multiple text lines

`--text` renders one line per occurrence and may be repeated; a single
argument may also contain real newlines or the two-character escape
`\n`:

```bash
# one line per flag (clearest in scripts)
cargo run -- once --text "line one" --text "line two" --renderer console

# a real newline inside one argument ($'...' is bash quoting)
cargo run -- once --text $'line one\nline two' --renderer console

# the two-character escape, portable across shells
cargo run -- once --text 'line one\nline two' --renderer console
```

## Running without hardware

For development on a workstation without an OLED panel:

```bash
cargo run -- dump --outfile frame.ppm   # renders one frame to a PPM image
cargo run -- once --page kuksa --renderer console   # ASCII art on stdout
cargo run -- once --page kuksa --renderer gif --outfile page.gif
cargo run -- signals                    # lists all catalog signal paths
cargo run -- check                      # validates config and hardware
```

GIF output records what the panel would show (white on black); the
repository keeps reference GIFs in [tests/gifs/](../tests/gifs/) —
regenerate them with `tests/generate-gifs.sh` (offline font samples)
and `tests/integrationtest.sh` (live pages, needs Docker).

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
- Panel stays dark — lower/raise the contrast in `src/oled/ssd1306.rs`
  if your panel needs a different value.

## See also

- [Page configuration](page-configuration.md) — the `${...}` template
  language: variables, formatting, defaults, aliases, error matrix.
- [Command reference](commands.md) — every command with real console
  output from a workstation and a Jetson.
- [Architecture](architecture.md), [Integration test](integrationtest.md)
  and [Troubleshooting](troubleshooting.md).
