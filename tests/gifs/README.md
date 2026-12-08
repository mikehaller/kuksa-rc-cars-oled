# Reference GIFs

Rendered output of `kuksa-oled-display --renderer gif`, kept in the
repository so the rendering can be inspected visually without OLED
hardware.  White pixels on black, like the panel.

| File | Content |
|------|---------|
| `font-<name>.gif` | sample text in each built-in font (8 px ink) |
| `size-spleen-<n>.gif` | spleen-5x8 at ink heights 6–16 px |
| `page-*.gif` | live pages from the integration test |
| `rotation.gif` | animated page rotation + blinking icon |

Regenerate:

```bash
./tests/generate-gifs.sh      # offline font/size samples
./tests/integrationtest.sh    # live pages + rotation (needs Docker)
```
