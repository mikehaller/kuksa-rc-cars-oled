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
                                    │ fonts/           │
                                    └───────┬──────────┘
                                            │ framebuffer (1-bpp)
                                    ┌───────▼──────────┐
                                    │ oled/            │
                                    │ i2c.rs — driver │
                                    └──────────────────┘
```

## broker.rs — Databroker client

A background thread runs a current-thread tokio runtime and keeps a
shared `BrokerState` up to date:

- `GetServerInfo` — Databroker name and version (refreshed every 30 s).
- `ListMetadata` — counts signals and actuators under the `Vehicle`
  root; branch nodes (no data type) are not counted.
- `Subscribe` — subscribes only to the signals the pages actually
  display (derived from the page templates), and counts datapoint
  notifications.  Only when a page uses the `${rate}` builtin does the
  client subscribe to *every* catalog signal, because the update-rate
  counter then needs the full load.  The initial value burst right after
  (re)connect is skipped so the rate reflects real updates.

The latest values of the signals referenced by the page templates are
kept — the watch list is derived from the templates (`pages.yaml` or
the built-in pages), not hard-coded.  When nothing is watched (and no
rate is shown), no subscription is made at all; the client just keeps
the connection state fresh. On connection errors the client reconnects
every second.

## main.rs — render loop

Reads snapshots of `BrokerState`, assembles the display lines for
the active page (rotation every `--page-secs`, or a pinned page via
`--page`) and hands the frame to the renderer.  The panel geometry
(`--oled-width`/`--oled-height`, default 128x32) drives the row count.
Signal handling (SIGINT/SIGTERM) sets a stop flag; the panel is
cleared on exit.

Debug paths: the `dump` command writes a single frame as PPM or PNG
(by file extension), `once --renderer console` prints ASCII art,
`--renderer gif` records frames into an animated GIF (the `GifPanel`
collects them in memory and `render::to_gif` encodes a two-colour
palette GIF), and `signals` lists the catalog paths — all work without
I²C hardware.

## render.rs + fonts/ — framebuffer and text

The framebuffer is a 1-bpp byte buffer in SSD1306 page-major layout
(page byte = 8 vertical pixels, LSB = top row of the page) whose size
follows the configured panel geometry (`Display`).

Text is rasterized at runtime with fontdue/ttf-parser from the
configured TrueType font.  Four fonts are compiled into the binary as
generated Rust source by `build.rs` (DejaVu Sans, Tom Thumb, Tom
Thumb Monospace, Spleen 5x8 and X11 5x7 from `assets/`), so the binary
needs no
font file on the target; any other TTF file can be loaded at runtime
via `--font-file` or the config file.  Bitmap fonts (Spleen, Tom Thumb)
render at their native design size so every pixel stays crisp;
`--font-size` only scales scalable fonts such as DejaVu Sans.

The line pitch is font-driven: one text line is as tall as the font's
ASCII ink, plus the configured `line_spacing` blank lines.  The first
ink row starts at pixel row 0 and text at column 0 by default;
`margin_top` / `margin_left` (config keys, or `--margin-top` /
`--margin-left`) add blank rows and columns around the text.

Line types:

- `Full` — plain text, left-aligned.
- `Pair` — label (left, truncated with `..` if needed) + value
  (right-aligned, never truncated).
- `Cells` — free text at absolute column positions (system page grid).

An optional status icon (check mark / warning triangle) is drawn in the
top-right corner.

## oled/ + i2c.rs — hardware

`i2c.rs` wraps a Linux `i2c-dev` file descriptor (open, address select,
raw write, combined write-then-read via `I2C_RDWR`).

`oled/oled.rs` holds the generic interface — the `Bus` trait and the
`Oled` panel trait.  `oled/ssd1306.rs` implements the SSD1306 driver
(charge pump on, page addressing, segment remap, contrast) and writes
full frames page by page.  The panel geometry (width/height) and the
I2C address are configurable, so other SSD1306 panels (e.g. 128x64)
work as well;
other controller chips can be added as sibling drivers.

## Generated code

`build.rs` generates `$OUT_DIR/built_in_fonts.rs`, which compiles the
bundled `assets/*.ttf` files into `&'static [u8]` arrays plus a
`BUILT_IN_FONTS` registry — that is how the fonts end up in the binary
without any font file on the target.  The Kuksa VAL v2 gRPC types come
from the official `kuksa-rust-sdk` crate, which compiles the upstream
protos during its own build step (requires `protoc` there).

## Code quality

The repository guards its quality with the tools below; `pre-commit
run --all-files` runs the first four over the whole tree.

| Gate | Command |
|------|---------|
| Formatting | `cargo fmt --all -- --check` |
| Lints | `cargo clippy --all-targets -- -D warnings` |
| Tests | `cargo test` |
| Rustdoc | `RUSTDOCFLAGS="-D warnings" cargo doc --no-deps` |
| Coverage | `cargo tarpaulin` (target: > 80 %) |
| Supply chain | `cargo deny check` (see `deny.toml`) |

`cargo deny` verifies the dependency tree against the RustSec
advisory database (known vulnerabilities), the license allow-list
(permissive licenses only), duplicate crate versions and unexpected
dependency sources.  Duplicate versions are warnings: the build
dependency chain of `kuksa-rust-sdk` pulls second versions of
`bitflags` and `hashbrown` that never reach the shipped binary.
Install the tool with
`cargo install cargo-deny` (or the prebuilt release archives).
