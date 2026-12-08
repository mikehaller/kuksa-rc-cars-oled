# Architecture

`kuksa-oled-display` is a single-binary Rust application with three
loosely coupled parts:

```text
┌────────────────┐   VAL v2 gRPC    ┌──────────────────┐
│ Kuksa          │◄─────────────────│ broker.rs        │
│ Databroker     │  subscribe/get   │ (background      │
└────────────────┘                  │  thread + tokio) │
                                    └───────┬──────────┘
                                            │ BrokerState (shared)
                                    ┌───────▼──────────┐
                                    │ main.rs          │
                                    │ refresh loop,    │
                                    │ page layout      │
                                    └───────┬──────────┘
                                            │ Frame
                                    ┌───────▼──────────┐
                                    │ render.rs        │
                                    │ font.rs          │
                                    └───────┬──────────┘
                                            │ framebuffer (1-bpp)
                                    ┌───────▼──────────┐
                                    │ oled-ssd1306.rs  │
                                    │ i2c.rs — driver │
                                    └──────────────────┘
```

## broker.rs — Databroker client

A background thread runs a current-thread tokio runtime and keeps a
shared `BrokerState` up to date:

- `GetServerInfo` — Databroker name and version (refreshed every 30 s).
- `ListMetadata` — counts signals and actuators under the `Vehicle`
  root; branch nodes (no data type) are not counted.
- `Subscribe` — subscribes to every signal and counts datapoint
  notifications, which yields the update rate as observed by this client.
  The initial value burst right after (re)connect is skipped so the rate
  reflects real updates.
- `GetValue` — reads the signal-provider version once per connection;
  the subscription stream keeps it fresh afterwards.

The latest values of a fixed watch list (CPU/GPU/memory utilization,
storage, power mode, battery voltage/current, network state) are kept for
the system page. On connection errors the client reconnects every second.

## main.rs — render loop

Reads snapshots of `BrokerState`, assembles the display lines for
the active page (rotation every `--page-secs`, or a pinned page via
`--page`) and hands the frame to the renderer.  The panel geometry
(`--oled-width`/`--oled-height`, default 128x32) drives the row count.
Signal handling (SIGINT/SIGTERM) sets a stop flag; the panel is
cleared on exit.

Debug paths: the `dump` command writes a single frame as PPM or PNG
(by file extension), `once --renderer console` prints ASCII art, and
`signals` lists the catalog paths — all work without I²C hardware.

## render.rs + font.rs — framebuffer and text

The framebuffer is a 1-bpp byte buffer in SSD1306 page-major layout
(page byte = 8 vertical pixels, LSB = top row of the page) whose size
follows the configured panel geometry (`Display`).

Text is rasterized at runtime with fontdue/ttf-parser from the
configured TrueType font — the bundled DejaVu Sans (`assets/`) by
default, any other TTF file via `--font` or the config file.  Glyphs
are rasterized at the configured pixel size, so the font can be
adjusted to the panel geometry without a build step.

Line types:

- `Full` — plain text, left-aligned.
- `Pair` — label (left, truncated with `..` if needed) + value
  (right-aligned, never truncated).
- `Cells` — free text at absolute column positions (system page grid).

An optional status icon (check mark / warning triangle) is drawn in the
top-right corner.

## oled-ssd1306.rs + i2c.rs — hardware

`i2c.rs` wraps a Linux `i2c-dev` file descriptor (open, address select,
raw write, combined write-then-read via `I2C_RDWR`).

`oled-ssd1306.rs` implements the SSD1306 driver (charge pump on, page
addressing, segment remap, contrast) and writes full frames page by
page.  The panel geometry (width/height) and the I2C address are
configurable, so other SSD1306 panels (e.g. 128x64) work as well;
other controller chips can be added as sibling drivers.

## Generated code

- gRPC client: generated at build time by `build.rs` from the vendored
  protos in `proto/` (requires `protoc`).
