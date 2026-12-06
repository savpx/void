# Void janitor

Approved design mockup for the Void janitor mascot and the animated idle
screen. It is kept here so the design work is not lost.

This folder is **not wired into the app**. Nothing under `src/`, `src-tauri/`,
`assets/`, the root `README.md`, `SPEC.md` or the build config imports it. It
is not part of the Tauri bundle and does not affect the shipped app.

## What this is

A self-contained 900 x 600 recreation of the idle screen with a small pixel
janitor who enters, sweeps the bottom band, leaves and loops. The idle UI is
static; only the mascot moves.

- Canvas: 900 x 600, black.
- Wordmark: Departure Mono 143 px, dim `O`.
- Pink bar: 88 x 2 px.
- Status: `v0.1.0 · 10 LOCATIONS · SCAN ONLY`.
- Scan panel: 460 x 55 px with a 2 px pink left border.
- Footer: `ENTER SCAN`.
- No version in the corner.

## Character

A small 8-bit janitor, front-facing, holding a grey broom on the viewer's left.

- 32 x 32 logical pixels, exported at 3x (96 px on screen).
- White flat cap, white face and shirt, pink bib overalls, grey broom, dark
  shoes with grey soles.
- 1 px `#3d3d3d` silhouette outline so the sprite separates from black.
- 9 frames: idle 1-2 (blink), walk 1-4, sweep 1-3.
- Nearest-neighbour only. No anti-aliasing, gradients or AI image generation.

## Timing

Absolute time from page load:

| Time | What happens |
| --- | --- |
| 0.00 - 2.00 s | Hidden off the right edge, 2 s entrance delay |
| 2.00 - 8.00 s | Walks in from x = 900 to x = 300 (6 s) |
| 8.00 - 12.50 s | Stops and sweeps, 3 cycles x 1.5 s = 4.5 s |
| 12.50 - 18.50 s | Walks back to the right edge, mirrored (6 s) |
| 18.50 - 18.65 s | Hidden gap (0.15 s) |
| 18.65 s | Loop restarts |

The CSS path animation is 16.65 s with a 2 s delay, 18.65 s total.

Sprite frame cadence is independent of the slow translation:

- Walk: 4 frames x 0.6 s = 2.4 s per strip loop. The 6 s walk covers 2.5 loops.
- Sweep: 3 frames at 0.6 / 0.6 / 0.3 s = 1.5 s per cycle. The 0.3 s last slot
  is the short reset hold. Three cycles fit 4.5 s.
- Idle: 2 frames x 0.9 s. It is only shown in the off-screen gap.

The walk uses CSS `steps(4)`. The sweep uses stepped `step-end` keyframes at
0 / 40 / 80 / 100%, equivalent to a variable-cadence `steps()` animation. The
sprite is scaled 3x with `image-rendering: pixelated`.

## Behaviour contract

- Idle screen only. The mascot stays in the bottom band and never enters the
  scan panel or the centred idle block.
- May overlap the footer text. It must never block interaction:
  `pointer-events: none` on the mascot and all children.
- Layer order: scan panel and idle content above the mascot, footer below it.
  The panel stays visually on top if the path ever overlaps it.
- `prefers-reduced-motion: reduce`: after the same 2 s delay, show one static
  idle frame at the stop position. No walking, no sweeping, no loop.
- Pause when the tab is hidden: a `visibilitychange` listener toggles
  `html.is-paused`, which pauses every janitor animation.
- Decorative only: `aria-hidden="true"` on the mascot.

## Palette

| Hex | Role |
| --- | --- |
| `#000000` | eyes, mouth, shoe uppers |
| `#ffffff` | cap, face, shirt, hands, broom binding |
| `#b8b8b8` | cap brim, neck shadow, soles, broom handle and bristles |
| `#ff5c8a` | overalls, straps, cuffs |
| `#3d3d3d` | 1 px outline |

## Files

| File | What it is |
| --- | --- |
| `README.md` | This file |
| `preview.html` | Main deliverable: idle screen and animated mascot |
| `notes.md` | Frame grid, palette, timings and verification notes |
| `janitor-sprite.png` | Labeled 5x sheet, 9 frames, grid and palette |
| `janitor-strip.png` | Clean 9-frame strip at 1x |
| `janitor-idle.png`, `janitor-walk.png`, `janitor-sweep.png` | 1x strips |
| `janitor-idle@3x.png`, `janitor-walk@3x.png`, `janitor-sweep@3x.png` | 3x strips used by the preview |
| `janitor.gif` | 480 x 150 looping action preview, 16.65 s, no entrance pause |
| `shot-0s.png`, `shot-3s.png`, `shot-4s.png` | Idle and entrance screenshots |
| `shot-8s.png` | Sweeping at the stop |
| `shot-15s.png` | Walking back, mirrored |
| `shot-19s.png` | Loop restart |
| `shot-reduced-2_5s.png` | Reduced-motion static frame |
| `build_sprites.py` | Source matrices and PNG/GIF exporter |
| `verify.py` | Playwright checks and screenshots |
| `DepartureMono-Regular.woff2` | Bundled preview font |

## How to open

Open `preview.html` in Chrome or Edge. Keep the folder intact: the font and
sprite strips are loaded by relative paths.

If the browser restricts local files, serve the folder:

```
cd docs/design/janitor
python -m http.server 8000
```

Then open `http://localhost:8000/preview.html`.

No build step is required. `verify.py` uses Playwright and local Chrome, and
running it rewrites the `shot-*.png` files in this folder. `build_sprites.py`
regenerates the sheet, strips and GIF from the pixel matrices. The preview uses
the bundled WOFF2; the sheet labels use a local Windows font (Consolas).
