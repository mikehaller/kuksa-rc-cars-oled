# Example configuration and pages

Two sample files for `kuksa-oled-display`:

| File | Purpose |
|------|---------|
| `kuksa-oled-display.yaml` | Optional program config; all fields optional. |
| `pages.yaml` | Page templates; built-ins are used when absent. |

Copy the files you want into the directory the program runs in:

```bash
cp examples/kuksa-oled-display.yaml .
cp examples/pages.yaml .
kuksa-oled-display serve
```

Both files are validated strictly: unknown keys are a hard error, so
the examples double as a schema reference.

## Config file

`kuksa-oled-display.yaml` configures the Databroker endpoint, the OLED
panel, the font, the text layout and the `serve` timing.  Command-line
flags override the file.  See `docs/user-guide.md` for the full option
list.

## Page file

`pages.yaml` defines `parameter:` (static `${name}` values),
`aliases:` (shortcuts to other templates) and `pages:` (one template
per page, rotated alphabetically).  The broker watch list is derived
from the templates — no VSS paths are hard-coded.  The example
references only signals the RC-car provider publishes
(`Vehicle.Speed`, `Vehicle.LowVoltageBattery.*`).
