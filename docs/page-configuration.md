# Page Configuration

Pages are multi-line text templates rendered onto the panel and
rotated by `serve`.  Their layout lives in an optional `pages.yaml`
in the working directory; without that file the two built-in pages
(`kuksa` and `system`) are used.  This page explains the template
language: variables, VSS signals, formatting, defaults, aliases and
the exact error behaviour.  See the [user guide](user-guide.md) for
the CLI around pages and [commands](commands.md) for worked runs.

## The pages.yaml file

```yaml
parameter:            # optional: static name -> value pairs
  car: RC-Car 1
aliases:              # optional: name -> template body shortcuts
  speed: ${Vehicle.Speed:.1f}
order: [overview]     # optional: rotation order (selects + orders)
pages:                # required, at least one entry
  overview: |
    ${car}
    Speed ${speed} km/h
```

- `parameter` — static strings, usable as `${name}`.
- `aliases` — shortcuts whose body is itself a template (see below).
- `pages` — page name -> multi-line template; YAML block scalars
  (`|`) keep the line breaks.  `--page <name>` pins one page.
- `order` — optional list of page names defining the rotation order;
  it also *selects* the pages (only the listed ones rotate, so a subset
  is fine).  Every name must be a defined page, and the list must not be
  empty.  Without `order` the pages rotate alphabetically.  The `serve`
  command overrides this with `--pages <list>`.
- Unknown keys are a hard error, and a `pages` map without entries is
  rejected (`pages.yaml: no pages defined`).
- When `pages.yaml` exists, the built-in pages are not offered; the
  file replaces them completely.

Only the variables a template actually references are watched at the
broker: the watch list is derived from the templates, so an unused
signal costs nothing.

## Variables: `${...}`

Everything inside `${...}` is a variable key; plain text is copied
through unchanged.  A dollar sign that is not followed by `{` is
plain text.

Escapes inside templates:

- `\$` renders a literal `$` (so `${` can appear verbatim when
  needed),
- `\\` renders a literal `\`,
- a backslash before anything else stays a literal backslash.

An unterminated `${` (no closing `}`) renders literally.

The key is resolved in this order:

1. `parameter` entries,
2. `aliases` entries (the alias body is rendered recursively, so it
   may contain formatting, defaults and other aliases),
3. built-in variables (next section),
4. VSS signal paths.

## Built-in variables

| Variable | Value |
|----------|-------|
| `broker.name` | databroker product name |
| `broker.version` | databroker version |
| `signals` | number of VSS signals in the catalog |
| `actors` | number of connected actors |
| `rate` | current update rate (values per second) |
| `connected` | `true` while the broker connection is up |

The status icon (check mark / warning triangle) is **not** a
variable: it is chosen by the page renderer, not by a template.

## VSS signals

A VSS signal is referenced by its full path:

```text
${Vehicle.LowVoltageBattery.CurrentVoltage}
```

Metadata is read with the `[unit]` accessor:

```text
${Vehicle.LowVoltageBattery.CurrentVoltage[unit]}
```

Only paths that exist in the databroker's VSS catalog resolve; a path
missing from the catalog renders `!ERR` (see *Resolution and
errors*).

## Formatting

A format spec after `:` formats a numeric value; only float
formatting is supported:

```text
${Vehicle.Speed}            -> 50          (raw string)
${Vehicle.Temp:.2f}         -> 21.46
${Vehicle.Temp:+.2f}        -> +21.46      (forced sign)
${Vehicle.Speed:06.2f}      -> 050.00      (zero-padded, width 6)
${Vehicle.Temp:.1f}         -> 21.5
```

The grammar is `[sign][0][width][.precision]f` with `.precision`
defaulting to `2`; anything else (other type characters, trailing
junk, non-numeric values) renders `!ERR`.

## Default values

Append `%<text>` to render a fallback whenever the variable has no
value — offline, not yet published, or missing from the catalog:

```text
${Vehicle.Speed:.1f%--}
${Vehicle.Nope:.2f%n/a}
```

The default is plain text: it is **not** formatted, so arbitrary
strings work for numeric signals.  A default may contain `:`; a `}`
inside a default must be escaped as `\}`.

## Aliases

Long VSS paths make tiny layouts unreadable; an alias keeps the page
body short:

```yaml
aliases:
  battery: ${Vehicle.LowVoltageBattery.CurrentVoltage:.1f}
pages:
  battery: |
    BAT ${battery} V
```

The alias body is rendered with the same context as the page, so
formatting, defaults, `[unit]` accessors and further aliases nest
freely.

## Resolution and errors

The renderer distinguishes three states, which is why defaults and
`!ERR` behave differently:

| Situation | Renders |
|-----------|---------|
| value available | the value (formatted if a spec is given) |
| path in catalog, no value yet (or offline) | blank, or the default |
| path **not** in the VSS catalog | `!ERR`, or the default |
| format spec invalid or value not numeric | `!ERR` |

While offline every VSS variable renders blank (or its default);
`${connected}` renders `false`.  `!ERR` therefore means "this page
references a signal your catalog does not know", while a blank means
"the signal exists but has no value yet" — useful during
(re-)connection phases.

## Built-in pages

Without a `pages.yaml` these two pages rotate (alphabetically):

```text
kuksa:
  ${broker.name%Kuksa: connecting...} ${broker.version}
  ${signals} VSS Signals ${actors} Actors
  VSS Updates                      ${rate}/s
system:
  BAT  ${Vehicle.LowVoltageBattery.CurrentVoltage:.1f%--} V
  CUR  ${Vehicle.LowVoltageBattery.CurrentCurrent:.2f%--} A
  PWR  ${Vehicle.LowVoltageBattery.CurrentPower:.0f%--} W
```

A commented, ready-to-copy variant lives in
[`examples/pages.yaml`](../examples/pages.yaml).

## Not supported

The template language deliberately stays small; the following are
**not** implemented and resolve like unknown paths (`!ERR` or the
default):

- pattern shortcuts such as `${.Comf.Temp}` (wildcard fragments),
- list/index accessors such as `${Vehicle.DetectedObjects[3]}` or
  `[...]` for the length,
- numeric broker ids (`${#37}`) or VSS UUID accessors,
- function calls or any scripting; `$(` is not a macro.

If you need such indirection today, do the lookup in a provider or
script and publish a dedicated signal.
