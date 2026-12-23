# xmrtui Logo Kit

**Direction:** Prompt M — Monero's **M** rotated 90° so its center V forms a `>` terminal prompt chevron inside a ring, paired with a custom geometric monoline `xmrtui` wordmark (cursor-block `i` dot).

## Palette

| Role | Hex | Usage |
|---|---|---|
| **Monero Orange** | `#FF6600` | Ring, `i` cursor-dot |
| **Terminal Dark** | `#141414` | Primary dark background, light-mode wordmark |
| **Terminal Light** | `#F5F5F5` | Primary dark-mode M & wordmark |
| **Monero Charcoal** | `#4C4C4C` | Light-mode M |

## Files

### Master SVGs
- `symbol-dark.svg` — Primary dark-mode mark (`#FF6600` ring + `#F5F5F5` M, transparent)
- `symbol-light.svg` — Light-mode mark (`#FF6600` ring + `#4C4C4C` M, transparent)
- `symbol-badge.svg` — App icon / avatar (`#141414` rounded square + primary mark)
- `symbol-mono-black.svg` / `symbol-mono-white.svg` — One-colour marks
- `lockup-horizontal-dark.svg` / `lockup-horizontal-light.svg` — Primary horizontal lockups
- `lockup-stacked-dark.svg` / `lockup-stacked-light.svg` — Stacked lockups

### Raster & Web
- `favicon.ico` — Multi-size favicon (16, 32, 48 px)
- `png/symbol-512.png` — Transparent 512×512 symbol
- `png/symbol-badge-512.png`, `png/symbol-badge-192.png`, `png/apple-touch-icon.png` — App/web icons
- `png/lockup-horizontal-dark.png`, `png/lockup-horizontal-light.png` — 1200×400 social/README banners
- `png/lockup-stacked-dark.png` — 800×640 stacked banner

## Usage Guidelines
- **Clearspace:** Keep at least `0.25×` the ring diameter clear around the mark.
- **Minimum size:** Symbol holds down to `16 px` (use `symbol-badge.svg` for favicons and avatars).
- **README embed (auto dark/light):**
  ```html
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo/lockup-horizontal-dark.svg">
    <source media="(prefers-color-scheme: light)" srcset="assets/logo/lockup-horizontal-light.svg">
    <img alt="xmrtui" src="assets/logo/lockup-horizontal-dark.svg" width="320">
  </picture>
  ```
