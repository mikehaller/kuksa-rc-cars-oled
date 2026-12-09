# Troubleshooting

## Diagnose first

Three commands isolate most problems without touching the panel:

```bash
kuksa-oled-display check     # config, I2C/SSD1306 and broker, exit code
kuksa-oled-display signals   # all VSS paths the databroker catalog has
kuksa-oled-display once --page kuksa --renderer console
                             # render a page as ASCII art, no hardware
```

`check` prints the resolved configuration (broker, bus, address,
geometry, font) and reports `OK`/`FAIL` per subsystem; exit code 1 if
anything failed.

## OLED stays black

- **`cannot open /dev/i2c-1: No such file or directory`** — I2C is not
  enabled or the bus number is wrong.  Enable it (`raspi-config` on
  Raspberry Pi style boards, device tree overlay on Jetson) or pass
  `--bus <n>`; verify with `ls /dev/i2c-*`.
- **`cannot open /dev/i2c-1: Permission denied`** — add the user to the
  `i2c` group (or run the service with the right privileges); see the
  service unit in the [user guide](user-guide.md).
- **`SSD1306 init failed` / nothing on the panel** — wrong address or
  panel not connected.  Scan with `sudo i2cdetect -y 1` (the panel is
  usually `0x3c`) and pass `--oled-addr`.
- **Garbled or shifted picture** — the geometry does not match the
  panel: `--oled-width`/`--oled-height` (height must be a multiple of
  8) must equal the real panel size; the driver adapts its init
  sequence to the height.
- **`OLED write failed`** — the I2C transfer failed mid-run; check the
  cabling and whether another process holds the bus.

## Broker connection

- **Warning triangle stays on** — no connection to the databroker.
  Verify the endpoint (`--broker`, default `http://127.0.0.1:55555`)
  and that the databroker is running; `check` reports the failure
  reason.
- **TLS/HTTPS endpoints** need a valid certificate chain; the plain
  default is unauthenticated HTTP on a trusted network.
- **Authentication errors** — pass `--token <file>` with the JWT the
  databroker expects (sent as the `auth-token` header).
- **Values show `-` / `n/a`** — the VSS paths the page reads are not
  in the loaded catalog.  List what is actually available with
  `signals`; the page only shows what the catalog provides.

## Display content

- **Pages do not rotate** — `--page-secs 0` disables rotation and
  `--page <name>` pins one page; both are intentional.
- **Page flashes / icon blinks** — by design: the status icon and the
  charging asterisk blink on opposite phases.
- **Text cut off with `..`** — the label does not fit the panel width;
  values are right-aligned and never truncated.  Use a narrower font
  (bitmap fonts keep their fixed size), a smaller `--font-size` for
  scalable fonts, or a wider panel (`--oled-width`).
- **Weird glyphs or missing characters** — `--font-file` must point to
  a TrueType file, or pick another built-in font with `--font-name`;
  the default is Spleen 5x8.  A font without the needed glyphs
  substitutes a default glyph.

## Configuration and CLI

- **`error: unknown field ...`** — `kuksa-oled-display.yaml` is
  strict: unknown keys are a hard error.  Check the spelling against
  the [user guide](user-guide.md).
- **Flags ignored** — command-line flags override the config file,
  which overrides compiled defaults; make sure you are not editing a
  second YAML file or a service unit with its own flags.
- **`--interval` / `--page-secs` rejected** — these only apply to
  `serve`.
- **`exit 2`** — argument or config error (the message says which);
  `exit 1` — a runtime check failed.
- **Nothing on stdout although the panel lights up** — messages go to
  stderr; raise or lower them with `--log error|warn|info|debug`
  (default `info`).  `--log debug` additionally prints the rendered
  source lines of `once --text`.

## Still stuck

Run `serve` with `--renderer console` on the workstation: the ASCII
rendering shows exactly what the panel would display, which separates
rendering problems from I2C/panel problems.  Add `--log debug` to see
operational details (including the rendered source lines) on stderr.
