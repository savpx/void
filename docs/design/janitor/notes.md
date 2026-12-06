# Void janitor - design exploration

Design mockup only. Nothing here is wired into the repository, and no repo file
was edited. Everything lives in this folder.

## Deliverables

| File | What it is |
| --- | --- |
| `preview.html` | 900 x 600 recreation of the idle screen with the animated janitor |
| `janitor-sprite.png` | Labeled 5x sheet: 9 frames, 32 x 32 grid, palette, frame names |
| `janitor-strip.png` | Clean 9-frame strip at 1x (32 px per frame) |
| `janitor-idle.png`, `janitor-walk.png`, `janitor-sweep.png` | 1x strips per state |
| `janitor-idle@3x.png`, `janitor-walk@3x.png`, `janitor-sweep@3x.png` | 3x strips used by `preview.html` (96 px per frame) |
| `janitor.gif` | 480 x 150 looping action preview, 16.65 s, no entrance pause |
| `shot-0s.png`, `shot-3s.png`, `shot-4s.png` | Chrome screenshots: idle, then entering |
| `shot-8s.png` | Sweeping at the stop position |
| `shot-15s.png` | Walking back, mirrored |
| `shot-19s.png` | Loop restart, entering from the right again |
| `shot-reduced-2_5s.png` | Reduced-motion state after the 2 s delay |
| `build_sprites.py` | Source of truth: pixel matrices, PNG strips, sheet, GIF |
| `verify.py` | Playwright checks and real-time screenshots |
| `DepartureMono-Regular.woff2` | Copied from the project so the type is faithful |

Keep the HTML next to the PNG strips and the font; it uses relative URLs.

## Character

Small 8-bit janitor, front-facing, holding a broom on the viewer's left.

- 32 x 32 logical pixels. Everything is authored in `build_sprites.py` as a
  character matrix and exported with nearest-neighbour scaling only.
- 1 px margin on all sides; the silhouette is never clipped.
- Friendly silhouette: wide white flat cap, white face, pink bib overalls over
  a white shirt, dark shoes with grey soles, grey broom.
- Pink cuffs on both wrists, pink straps, white shirt visible at the sides of
  the bib.
- No anti-aliasing, no gradients, no AI generation.

## Frame grid

Frames are ordered left to right in the strips and in each row of the sheet.

| Index | Frame | Row / column in `janitor-sprite.png` | Notes |
| --- | --- | --- | --- |
| 0 | idle 1 | IDLE / 1 | eyes open, broom resting on the ground |
| 1 | idle 2 | IDLE / 2 | blink, otherwise identical |
| 2 | walk 1 | WALK / 1 | left foot forward |
| 3 | walk 2 | WALK / 2 | passing, right foot lifted 1 px |
| 4 | walk 3 | WALK / 3 | right foot forward |
| 5 | walk 4 | WALK / 4 | passing, left foot lifted 1 px |
| 6 | sweep 1 | SWEEP / 1 | broom pulled far left, handle tilted |
| 7 | sweep 2 | SWEEP / 2 | broom mid-stroke |
| 8 | sweep 3 | SWEEP / 3 | broom close to the feet, completing the pull |

The sheet is 5x (160 px per cell) with row labels, frame labels, a 32 x 32
reference grid behind the art, and a palette legend.

## Palette

Only these colours are used inside the sprite:

| Hex | Role |
| --- | --- |
| `#000000` | eyes, mouth, shoe uppers |
| `#ffffff` | cap, face, shirt, hands, broom binding |
| `#b8b8b8` | cap band/brim, neck shadow, soles, broom handle and bristles |
| `#ff5c8a` | overalls, straps, cuffs |
| `#3d3d3d` | 1 px outline around the silhouette |

The preview screenshots were checked for exact palette colours in the sprite
region: 5 unique colours, zero intermediate blends.

## Animation timings

`preview.html` is a 900 x 600 fixed canvas. The idle UI is static; only the
janitor moves.

Absolute time from page load:

| Time | What happens |
| --- | --- |
| 0.00 - 2.00 s | Janitor hidden off the right edge (2 s entrance delay) |
| 2.00 - 8.00 s | Walks in from x = 900 to x = 300 (600 px, 6 s) |
| 8.00 - 12.50 s | Stops and sweeps: 3 cycles x 1.5 s = 4.5 s |
| 12.50 - 18.50 s | Walks back to the right edge, sprite mirrored (6 s) |
| 18.50 - 18.65 s | Idle frame, still off-screen (0.15 s hidden gap) |
| 18.65 s | Loop restarts (16.65 s action + 2 s entrance delay) |

The CSS animation starts a few dozen milliseconds after page load, so the
first sweep frame appears at about 8.05 s rather than exactly 8.00 s. The
screenshot at t = 8 was taken at `pathTime = 8043 ms` to catch the visible
sweep, with the janitor already at x = 300.

Sprite frame rates:

- idle: 2 frames x 900 ms = 1.8 s (only shown in the off-screen gap)
- walk: 4 frames x 600 ms = 2.4 s; the 6 s walk-in covers 2.5 walk loops
- sweep: 3 frames at 600 / 600 / 300 ms = 1.5 s per cycle; 3 cycles = 4.5 s
  The last 300 ms is the short reset hold after the pull, so the two moving
  frames keep the requested ~0.6 s cadence.

CSS frame animations are independent of the translation:

- `walkFrames`: `steps(4)`, 2.4 s, infinite, starts at 2 s
- `sweepFrames`: stepped keyframes at 0 / 40 / 80 / 100%, 1.5 s, infinite,
  starts at 8 s; 0.6 s + 0.6 s + 0.3 s
- `idleFrames`: `steps(2)`, 1.8 s, infinite

The walk-in/stop/walk-back path is one 16.65 s keyframe timeline with
`linear` movement. The three sprite layers are shown and hidden with
`step-end` opacity keyframes at 36.036%, 63.063% and 99.099%. The janitor is
96 px (3x) with `image-rendering: pixelated`.

Behaviour:

- `pointer-events: none` on the janitor and all children.
- Layer order: scan panel/content (`z-index: 3`), janitor (`2`), footer (`1`).
  The panel therefore stays above the mascot if the path ever overlaps it.
- `prefers-reduced-motion: reduce`: the janitor appears after the same 2 s
  delay as one static idle frame at the stop position; no walking, no sweep.
- `visibilitychange`: when the tab is hidden, `html.is-paused` pauses every
  janitor animation with `animation-play-state: paused`.

## Idle screen values

Taken from the real idle screen at 900 x 600:

- wordmark 143 px Departure Mono, dim `O` at 45% white
- pink bar 88 x 2 px, margin-top -10 px
- status 11 px, 0.12em tracking, `v0.1.0 · 10 LOCATIONS · SCAN ONLY`
- scan panel 460 x 55 px, 2 px pink left border, 4% white surface
- footer `ENTER SCAN`, 20 px from the left and bottom
- whole idle block lifted 88 px

No version is shown in a corner; `v0.1.0` appears once, in the status line.
No invented testimonials, metrics or marketing copy.

## Verification

Environment: Google Chrome 158.0.8127.108, Playwright, Python 3.12, Pillow.
Screenshots were taken with real wall-clock time, not a virtual-time budget.
All are 900 x 600.

Checked with `verify.py` and by inspecting the images:

- t = 0 s: no janitor; idle screen only. `janLeft = 900`, all sprite layers
  opacity 0.
- t = 1.8 s: still no janitor (2 s delay holds).
- t = 2.3 s: janitor is entering from the right, walk layer visible,
  `janLeft ≈ 879`.
- t = 3 s: `janLeft ≈ 806` (nominal 800), walk layer visible.
- t = 4 s: `janLeft ≈ 706` (nominal 700), walk layer visible.
- t = 8 s: screenshot taken at `pathTime ≈ 8040 ms`; `janLeft = 300`, sweep
  layer visible, walk layer hidden.
- Sweep frame samples: at 8.25 / 8.70 / 9.30 / 9.65 s the sweep background
  position was `0 / -96 / -192 / 0 px`, confirming the 0.6 / 0.6 / 0.3 s
  cadence and the 1.5 s cycle.
- t = 15 s: `janLeft ≈ 544` (nominal 550), walking back,
  `transform: matrix(-1, 0, 0, 1, 0, 0)`.
- t = 19 s: `janLeft ≈ 871` (nominal 865), loop restarted, walk layer visible,
  mirror reset to `matrix(1, 0, 0, 1, 0, 0)`. Only the left edge of the sprite
  is on screen at this exact moment.
- Sprite region colours at t = 8: exactly the 5 palette colours, no blends.
- `elementFromPoint(350, 540)` while the janitor is at x = 300 returns the
  stage, not the janitor: `pointer-events: none` works.
- Synthetic `visibilitychange` with `document.hidden = true`: `is-paused`
  class present, animation play state `paused`.
- Reduced motion at 0.9 s: parent opacity 0. At 2.5 s: parent opacity 1, idle
  layer visible, background position `0% 0%`, no animation on the layers.
- Layout computed values match: 143 px wordmark, 88 x 2 pink bar, 460 x 55
  panel with a 2 px pink border, 20 px footer inset, one `v0.1.0`.
- GIF: 244 stored frames (Pillow merged duplicate frames), 16.65 s total,
  480 x 150, 5 colours. It loops the action without the preview's 2 s entrance
  pause; the ground line is `#3d3d3d`. GIF timing is quantized at 20 fps, so
  the sweep holds land at roughly 0.55-0.65 s rather than exactly 0.60 s; the
  HTML preview is the exact timing reference.

## Not verified

- A real OS-level hidden tab. Headless Chromium keeps both test tabs visible,
  so the pause was verified with a synthetic visibility event plus the CSS
  rule, not with a physically hidden window.
- Firefox or Safari rendering (Chrome only).
- The real Tauri app. The preview is a standalone design mockup; it does not
  call scan, and the scan button has no action.
- 360 px and 768 px layouts. The canvas is intentionally fixed at 900 x 600
  for this design review, not a responsive product page.
- Screen reader behaviour. The janitor is `aria-hidden="true"` and decorative.

## Rebuild

```
python build_sprites.py
python verify.py
```

`build_sprites.py` regenerates the sheet, strips and GIF from the matrices.
`verify.py` requires Playwright and local Chrome; it recreates the screenshots
and prints the computed layout and animation state.
