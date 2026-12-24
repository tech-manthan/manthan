# Manthan logo

The mark is a **mor pankh** (peacock feather), drawn as a symbol and leaning as if it just moved. It refers to Krishna, and to *manthan* (churning), without showing any deity's figure. The design was approved on 2026-12-24.

| File | Use |
|---|---|
| `mark.svg` | The mark on light backgrounds |
| `mark-on-dark.svg` | The mark on dark backgrounds |
| `mark-mono.svg` | One colour (`currentColor`), for print, stamps and engraving |
| `mark-small.svg`, `mark-small-on-dark.svg` | Solid version for 24 px and below |
| `favicon.svg`, `favicon.ico` | Browser tab icon (the SVG follows light and dark mode) |
| `app-icon.svg`, `app-icon-accent.svg` | App icon tiles, dark and accent |
| `png/` | Rendered sizes: app icons 1024/512/192, Apple touch icon 180, marks 512, favicons 32/16 |

## Rules

- Use the full mark at 32 px and above; below 24 px use the small version.
- Keep clear space around the mark of at least the height of the eye.
- Colours: ink `#17181A`, light `#F1F1EF`, accent `#FF5B1F`. On an accent tile use `#C2410C` so white stays readable.
- The logo is a theme setting: buyers can replace it with their own (white-label).

## Changing it

Edit `build.py` (the SVG paths and colours live there) and run `python3 assets/brand/build.py`. It writes the SVGs, then renders the PNGs and `favicon.ico` with headless Chrome.
