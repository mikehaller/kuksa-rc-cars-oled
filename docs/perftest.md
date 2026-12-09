<!-- SPDX-License-Identifier: Apache-2.0 -->

# Performance / Efficiency Test

`kuksa-oled-display` is designed to run as a low-priority helper on
embedded systems (e.g. the Waveshare Racer Jetson Nano): it must idle
cheaply between display updates and keep its memory footprint small.
`tests/perftest.sh` measures exactly that on the real process.

## What it measures

The script starts the release binary headless
(`serve --renderer console` against an unreachable broker endpoint —
the worst idle case, because the broker client keeps retrying) and
samples, over a configurable window (default 20 s):

* **Average CPU usage** from `utime + stime` in `/proc/<pid>/stat`
  (one full core = 100 %).  The serve loop renders at the configured
  interval (default 1 Hz) and sleeps in between, so the expected value
  is far below 1 %.
* **Peak RSS** (`VmRSS` in `/proc/<pid>/status`, sampled once per
  second).  The binary keeps one framebuffer plus the broker state
  (watched signal values, the VSS catalog) in memory; a few MiB is
  expected.
* **Nice value** (field 19 of `/proc/<pid>/stat`): `serve` lowers its
  process priority at startup (default nice 10, see `--nice`) so the
  display loop yields CPU to other workloads on the same machine.

## Running it

```bash
./tests/perftest.sh                  # 20 s window, default limits
PERFTST_SECS=60 ./tests/perftest.sh  # longer window
```

Tunables (environment variables):

| Variable            | Default | Meaning                          |
| ------------------- | ------- | -------------------------------- |
| `PERFTST_SECS`      | `20`    | measurement window in seconds    |
| `PERFTST_CPU_MAX`   | `2`     | allowed average CPU percent      |
| `PERFTST_RSS_MAX`   | `32768` | allowed peak RSS in KiB          |
| `PERFTST_NICE`      | `10`    | expected minimum nice value      |

The test needs Linux (`/proc`) and passes on the x86_64 workstation as
well as on the aarch64 target — run the same script on the device for
the production numbers (see `docs/integrationtest.md` for how the
release binary gets there).

## Typical results (x86_64 workstation, release build)

```
measurement window: 10s
average CPU usage:  0.000% (of one core, limit 2%)
peak RSS:           3964 KiB (limit 32768 KiB)
nice value:         10 (expected >= 10)
OK: serve loop is CPU- and memory-efficient
```

## Design notes behind the numbers

* The broker client runs in its own thread with a current-thread tokio
  runtime; when no datapoints arrive the thread just waits on the
  subscription stream — no polling.
* The render loop sleeps between frames (in short slices so SIGINT
  stays responsive); no frame is rendered while nothing changes.
* `BrokerState::snapshot()` shares the (large) VSS catalog and unit
  maps via `Arc`, so a frame snapshot only copies the small map of
  watched signal values.
* The GIF renderer caps its recorded frames (1000) so a long `serve`
  run cannot grow without bound.