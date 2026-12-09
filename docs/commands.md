# CLI Command Reference

This page documents every command of the `kuksa-oled-display` binary
from a user's perspective, with real console output as the example.
All examples were captured with the built **release** binary, never
with `cargo run`:

- Workstation: `target/release/kuksa-oled-display`, an x86_64 Linux
  build without OLED hardware; broker commands point at the lab
  databroker at `http://192.0.2.89:55555`.
- Jetson (Waveshare racer, Ubuntu 18.04, aarch64): the static musl
  build `dist/kuksa-oled-display-aarch64` (see `build-aarch64.sh`),
  talking to its local databroker (`http://127.0.0.1:55555`) and to
  the real SSD1306 panel.

In the ASCII art of the console renderer a `#` is a lit pixel and a
space an unlit one.  Log lines (`[info]`, `[warn]`, ...) go to
stderr; the captured blocks merge both streams so the output reads as
one.

Exit codes: `0` success, `1` runtime failure (hardware, broker), `2`
argument or configuration error.  See the [user guide](user-guide.md)
for the full option table and
[troubleshooting](troubleshooting.md) for error messages.

## serve

Runs until SIGINT/SIGTERM, rendering the page (rotating pages every
`--page-secs`) onto the OLED every `--interval` seconds.  Without
hardware use `--renderer console`: the ASCII art of the current frame
goes to stdout.  The example ran for four seconds against the lab
databroker (output truncated after ten rows):

```text
[info] kuksa-oled-display v0.1.0
[warn] line 3 reaches 179 px, the panel is 128 px wide: clipping
#  #      #                                                       #     #                                                 #     
#  # #  # #  #  ###  ##             ###  ##  ###  ###   ###  ### ###       ###   ###                                     # #    
###  #  # # #  #       #   #       #    #  # #  # #  # #  # #     #    ##  #  # #  #                                    # # #   
#  # #  # ##    ##   ###           #    #  # #  # #  # #### #     #     #  #  # #  #                                   #  #  #  
#  # #  # # #     # #  #           #    #  # #  # #  # #    #     #     #  #  #  ##                                    #     #  
#  #  ### #  # ###   ###   #        ###  ##  #  # #  #  ###  ###   ##   ## #  #    #   #    #    #                     #  #  #  
                                                                                ###                                    #######  
                                                                                                                                
                                                        #                                  #                                    
 ##       #  #  ###  ###       ###   #                  #              ##        ##        #                                    
```

The `[warn]` line is the renderer telling the truth: with 339 VSS
signals the built-in *system* page's third line is wider than the
128 px panel and gets clipped at the right edge.  The same run on the
Jetson produced the same art; there the default `oled` renderer
drives the panel instead of stdout.

## check

Validates config, hardware and broker connectivity, then exits.  On
the Jetson everything passes (exit code 0):

```text
[info] kuksa-oled-display v0.1.0
config:
  broker:      http://127.0.0.1:55555
  token:       (none)
  i2c bus:     1
  oled addr:   0x3c
  panel:       128x32
  font:        built-in 'spleen-5x8' (default) (7.0px)
  interval:    1.0s
  page secs:   5.0
hardware:    OK (SSD1306 at 0x3c on /dev/i2c-1)
broker:      OK (databroker 0.7.2, 339 signals)
all checks passed
```

On the workstation the same command fails the hardware step and
exits with code 1 — the expected platform difference:

```text
[info] kuksa-oled-display v0.1.0
config:
  broker:      http://192.0.2.89:55555
  token:       (none)
  i2c bus:     1
  oled addr:   0x3c
  panel:       128x32
  font:        built-in 'spleen-5x8' (default) (7.0px)
  interval:    1.0s
  page secs:   5.0
hardware:    FAIL (No such file or directory (os error 2))
broker:      OK (databroker 0.7.2, 339 signals)
checks failed
```

## dump

Renders one page and writes it to `--outfile`; the extension picks
the format (`.png` or `.ppm`).  The workstation example writes a
128x32 one-bit PNG:

```text
[info] kuksa-oled-display v0.1.0
wrote /tmp/cmds/ws-system.png (page system)
```

The Jetson wrote the same page to its disk:

```text
[info] kuksa-oled-display v0.1.0
wrote /tmp/jt-system.png (page system)
```

## signals

Lists every VSS signal path in the databroker catalog, one per line,
after the startup log line.  The lab catalog holds 339 signals; here
the first five:

```text
[info] kuksa-oled-display v0.1.0
Vehicle.Connectivity.Ethernet.LinkSpeed
Vehicle.Connectivity.ActiveInterface
Vehicle.Connectivity.WiFi.InterfaceName
Vehicle.Constants.System.Memory.BusWidthBits
Vehicle.Constants.System.Battery.FullVoltage
```

The Jetson's local catalog is the same (340 lines including the
startup line).

## once

Renders a single page or text and exits.  One of `--page` or
`--text` is required.

`--text` may be repeated — one line per occurrence — and a single
argument may contain the two-character escape `\n` (see the user
guide, *Multiple text lines*).  Workstation, console renderer:

```text
[info] kuksa-oled-display v0.1.0
#  # #  # #  #  ###  ##        ##  #     ### ###                                                                                
#  # #  # #  # #    #  #      #  # #    #    #  #                                                                               
###  #  # ###   ##  #  #      #  # #    ###  #  #                                                                               
#  # #  # #  #    # ####      #  # #    #    #  #                                                                               
#  # #  # #  #    # #  #      #  # #    #    #  #                                                                               
#  #  ### #  # ###  #  #       ##   ###  ### ###                                                                                
                                                                                                                                
                                                                                                                                
               #          #         #                                                                                           
               #          #         #     #                                                                                     
#  #  ##   ### #  #  ### ###   ##  ###        ##  ###                                                                           
#  # #  # #  # # #  #     #      #  #    ##  #  # #  #                                                                          
#### #  # #    ##    ##   #    ###  #     #  #  # #  #                                                                          
#### #  # #    # #     #  #   #  #  #     #  #  # #  #                                                                          
#  #  ##  #    #  # ###    ##  ###   ##   ##  ##  #  #                                                                          
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
                                                                                                                                
```

The same command on the Jetson with the built-in *system* page
(`once --page system --renderer console`), first eight of 32 art rows:

```text
[info] kuksa-oled-display v0.1.0
###   ##  #####                         #  #                                                                                 #  
#  # #  #   #                           #  #                                                                                ##  
###  #  #   #                           #  #                                                                           #   ##   
#  # ####   #            #### ####      #  #                                                                           ## ##    
#  # #  #   #                            ##                                                                             ###     
###  #  #   #                            ##                                                                                     
                                                                                                                                
                                                                                                                                
# ... 32 art rows in total
```

Dropping `--renderer console` writes one frame to the real panel;
the Jetson run exits 0 after the frame is on the glass:

```text
[info] kuksa-oled-display v0.1.0
```

## clear

Turns all OLED pixels off and exits.  On the Jetson the panel goes
dark (exit code 0):

```text
[info] kuksa-oled-display v0.1.0
```

On the workstation there is no panel to clear; the command logs an
error and exits with code 1 instead of panicking:

```text
[info] kuksa-oled-display v0.1.0
[error] cannot open /dev/i2c-1: No such file or directory (os error 2) (use 'dump' or '--renderer console' without hardware)
```

## help and version

`--version` prints the name and version; `--help` prints the command
and option overview (reproduced in the README and the user guide):

```text
kuksa-oled-display 0.1.0
```
