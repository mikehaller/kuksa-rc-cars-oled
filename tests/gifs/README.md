# Reference GIFs

Rendered output of `kuksa-oled-display --renderer gif`, kept in the
repository so the rendering can be inspected visually without OLED
hardware.  White pixels on black, like the panel.

| File | Content |
|------|---------|
| `font-<name>.gif` | sample text in each built-in font at its native size |
| `page-*.gif` | live pages from the integration test |
| `rotation.gif` | animated page rotation + blinking icon |

Bitmap fonts render at their native pixel size; DejaVu Sans is
scalable, its sample uses em 12 on a 128x64 panel.

Regenerate:

```bash
./tests/generate-gifs.sh      # offline font/size samples
./tests/integrationtest.sh    # live pages + rotation (needs Docker)
```
