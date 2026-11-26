# Sendling logo — usage guide

## The idea

An **s made of two hooks of one ring**. The upper hook (Ember) is the
sender, the lower one is the receiver; the gap between them is the handover.
It reads as the initial of the name and as what the app does.

## Construction

- One ring, radius 44, stroke 29 (on a 256 grid), round caps.
- Upper hook: from 30° to 270°, centred 22 left and 44 up of the centre.
- Lower hook: the upper one rotated 180° about the centre.
- Masters are filled outlines (no strokes, no live text); `build.py`
  regenerates every file from these numbers.

**Small cut** (`symbol-small*.svg`): radius 42, stroke 34, hooks 31 apart.
Use it at **32 px and below** (tray, favicon, small toolbar icons): the
heavier stroke and wider gap keep the handover open at 16 px.

## Colour

| Name | HEX | RGB | CMYK | Use |
|---|---|---|---|---|
| Ember | `#F2552C` | 242 85 44 | 0 65 82 5 | Sender hook, accents, graphics (3.4:1 on white) |
| Ember Deep | `#C2401A` | 194 64 26 | — | Brand-coloured **text** and links (5.2:1 on white, AA) |
| Ink | `#16171C` | 22 23 28 | — | Receiver hook, wordmark, dark backgrounds |
| Paper | `#FFFFFF` | 255 255 255 | — | Backgrounds, receiver hook on dark |

Pantone: match Ember on a printed swatch (closest family: Warm Red / 172 C)
before any print run; not verified.

Approved combinations:

- **Colour** — Ember + Ink on white or light neutrals (`*-color.svg`).
- **Reversed** — Ember + White on Ink or dark photos (`*-reversed.svg`).
- **One colour** — all Ink, all White, or all Ember (`export/*-black|white|mono-f2552c.svg`)
  for single-colour print, embroidery, engraving and system tray icons that
  must follow the OS theme.

Never swap the hook colours (Ember is always the upper, sending hook), never
add a third colour, gradients or shadows.

## Lockups

| File | When |
|---|---|
| `lockup-horizontal*.svg` | Default: headers, README, website, about dialogs |
| `lockup-stacked*.svg` | Square spaces: splash, social cards, stickers |
| `symbol*.svg` | App icon, tray, favicon, avatars — where the name is already present |
| `wordmark*.svg` | Rare: only when the symbol appears elsewhere on the same surface |

The wordmark is Figtree (SIL Open Font License, `fonts/OFL.txt`) at weight
650, tracking −1.2 %, outlined to paths. Do not retype it; use the files.

## Clear space and minimum size

- Clear space on every side: the **stroke width** of the hook in the
  artwork (29/256 of the symbol height). Nothing enters it.
- Minimum sizes: symbol **16 px** (small cut below 32 px); horizontal
  lockup **96 px wide** on screen, **25 mm** in print; stacked lockup
  **64 px wide**.

## App and web icons

- `app-icon.svg` / `export/app-icon.png` (1024): Ember + White on an Ink
  rounded tile — the desktop app icon (`[app.icon]` in `istmo.toml`).
- `app-icon-light.svg`: on a white tile, for light-only stores.
- `export/favicon.ico|svg`, `favicon-16/32/48.png` (small cut),
  `apple-touch-icon.png`, `icon-192/512.png`, `maskable-512.png`
  (mark within the 80 % safe zone), `site.webmanifest`,
  `head-snippet.html` for the website `<head>`.

## Don't

- Rotate, mirror, skew or close the gap.
- Re-space the hooks, change the stroke or redraw with a font's "s".
- Put the colour version on mid-tones where Ember drops below 3:1; use the
  one-colour version instead.
- Add effects (glow, bevel, outline), or place it in a container shape
  other than the app tile.
- Use Google's Quick Share name or artwork next to it as if they were one
  brand.

## Motion (direction, not yet built)

The handoff animates naturally: the upper hook rotates along its ring into
the gap and the lower hook continues the turn — usable as the transfer
progress indicator and the loading state.

## Files

```
build.py                 regenerates kit/ from the geometry and the font
fonts/Figtree.ttf        OFL; fonts/OFL.txt
kit/                     SVG masters (symbol, small cut, lockups, wordmark, app icons, web tiles)
kit/export/              one-colour SVGs, PNGs, favicon.ico, web icon set, manifest
presentation.html        presentation with mockups; slides/presentation-full.png
concepts/                the three explored directions (round 1)
```

Trademark: no clearance search has been done. Run one (WIPO, USPTO, EUIPO,
reverse image search) before public launch.
