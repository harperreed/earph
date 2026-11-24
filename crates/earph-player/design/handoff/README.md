# Player — design handoff (take 1)

A small desktop music player for Windows, macOS and Linux, to be built in Rust with gpui.
A focused core window plus three palettes that snap to it. Frosted material, flat controls,
one accent colour taken from the album art.

Live canvas: https://claude.ai/artifact/Nq6jbhF1AmyuhqUDTrA8CN#page-v1

**Status of this package.** The designs were written as markup and have not been rendered or
pixel-checked by the author, and there are no screenshots in this zip. Treat the numbers below
as the spec and the canvas as the picture. If the two disagree, tell the designer.

## What's in the zip

| Path | What it is |
|---|---|
| `README.md` | This spec |
| `tokens.json` | Every colour, type size, radius and dimension |
| `tokens.rs` | The same tokens as plain Rust constants (no framework types) |
| `assets/glyphs/*.svg` | The six signal-path glyphs, 24px, `currentColor` |
| `assets/icons/*.svg` | Previous, play, pause, next, 24px, `currentColor` |
| `source/Player.dc.html` | The single source for every screen. All values in this spec come from its `renderVals()` |
| `source/V1*.dc.html`, `PlayerDark.dc.html` | One-line wrappers that show `Player` in a given state |

The `.dc.html` files only render inside the design canvas. Open them as text: the markup is the
structure, and `renderVals()` holds the styles. `Player.dc.html` also contains two rejected
looks (`soul: "retro"` and `"pixel"`); ignore those branches. Take 1 is `soul: "nods"`.

## Principles

1. **One small object.** The core is 380 × 300 and not resizable. It should feel like a utility, not an app with pages.
2. **Palettes, not screens.** Playlist, Signal and Output are separate small windows that snap to the core and to each other. There is no library.
3. **The display is the hero.** A black screen showing the track and the signal path as a live graphic.
4. **Flat controls.** A key is a border and a fill. No gradients, bevels, inner shadows or fake knobs. The only shadow is the window's own.
5. **One accent, from the album.** Everything else is neutral.
6. **Follows the system appearance.** Light and dark are both first-class. The display is black in both.
7. **Period touches, sparingly.** Two pinstripes in the title bar, a round close box, a bitmap time readout.

## Windows

| Window | Size | Notes |
|---|---|---|
| Core player | 380 × 300 | Always present unless collapsed |
| Collapsed bar | 380 × 46 | The core, shrunk. Replaces the core, never shown alongside it |
| Playlist | 380 × 244 | Snaps under the core |
| Signal | 320 × 300 | Snaps right of the core. Grows to 320 × 552 with the EQ open |
| Output | 320 × 244 | Snaps under Signal. Hidden while the EQ is open |
| About | 320 × 340 | Centred dialog |
| Command palette | 440 wide | Floats over everything, on a `rgba(0,0,0,0.28)` scrim |
| Filter menu | 252 wide | Pops up 4px below the Filter row, 56px in from the palette's left edge |

**Snapping.** Snapped windows sit 8px apart; they do not touch. Default arrangement: core
top-left, Playlist below it, Signal to its right, Output below Signal. The full cluster is
708 × 552.

**Window material.** Fill `windowFill` over a background blur (28px radius, 1.6 saturation),
1px `windowBorder`, 12px corner radius, shadow `0 16px 44px rgba(0,0,0,0.24)`. Popovers
(menu, command palette, About) use the more opaque `popoverFill`, 10px radius and shadow
`0 22px 60px rgba(0,0,0,0.38)`.

**Title bar** (24px, 8px horizontal padding, 8px gaps, 1px `rowLine` below), left to right:

- Close box: 11 × 11 circle, 1px `sub` outline, no fill.
- Pinstripes: a 3px-tall strip with a 1px `rowLine` on its top and bottom edge, filling the space.
- Title: Inter 11.5 / 600.
- Pinstripes again.
- Core only: collapse box, 11 × 11 with 3px radius, 1px `sub` outline and a 5 × 1 bar centred in it.

The whole title bar is the drag region. The collapsed bar has no title bar; all of it drags.

## Core player

12px padding, then two stacked parts with a 12px gap: the display (fills the remaining height)
and the key row (44px).

### Display

Background `#0B0C0E`, 8px radius, padding 12 / 12 / 8. Three rows, spaced apart vertically.

**Row 1 — track.** 12px gaps, vertically centred.

- Artwork: 56 × 56, 5px radius.
- Text column: title (Inter 14 / 600, `#F2F2F0`), then artist · album (Inter 11.5, `#A4A9B0`), then a tag such as `03/10 · FLAC 24/192` (JetBrains Mono 9.5, +0.04em, `#A4A9B0`). 3px between lines; title and artist truncate with an ellipsis.
- Right column, right-aligned: elapsed time (Pixelify Sans 44 / 500, line-height 0.9), then remaining time in the tag style.

**Row 2 — signal path.** A strip 44px tall, inset 22px left and right.

- Rail: a 1px `#3A3D42` line 9px from the top, full width.
- Six nodes with centres at 0, 20, 40, 60, 80 and 100% of the strip width. Each is a glyph centred in an 18 × 18 box filled with the display background (so the rail appears to pass behind it), with a label 8px below in the tag style.

| # | Stage | Glyph | Glyph size | Display label |
|---|---|---|---|---|
| 1 | Source | Ring | 10 diameter, 2 stroke | `SRC` |
| 2 | Gain | Bar | 12 × 4 | `GAIN` |
| 3 | EQ | Square | 9 | `EQ` |
| 4 | Filter | Diamond | 8, rotated 45° | `SINC` (short name of the chosen filter) |
| 5 | Modulator | Dome | 11 × 7, 6px top corners | `ΣΔ7` (short name of the chosen modulator) |
| 6 | Output | Dot | 11 diameter | `DSD256` (the current output rate) |

- Glyphs are `#F2F2F0`. The output glyph and its label are always the accent colour.
- **Pulses.** Four 4 × 3 rectangles ride the rail, 25% apart, moving left to right and wrapping. In the mock they advance 1.6% of the strip every 90ms, so one crossing takes about 5.6 seconds. A pulse is `#F2F2F0` until it passes 80%, then accent.
- **Node flash.** A node's glyph turns accent while any pulse is within 4% of it.
- The strip is a click target that opens the Signal palette.

The pulses are decorative: they show that audio is flowing, not its level. Stop them when paused.

**Row 3 — seek.** A 10px-tall hit area holding a 2px `#3A3D42` track, an accent fill to the
play position, and a 3 × 8 `#F2F2F0` thumb.

### Key row

44px tall, three groups with 10px between them.

- **Transport:** previous (46 wide), play/pause (54), next (46), 4px apart. 14px icons.
- **Volume:** eight equal segments filling the leftover width, 3px apart, 2px radius. Lit segments are solid `ink`; unlit are a 1px `keyBorder` outline. The mock shows 5 lit for −12 dB. The step size per segment is not decided (see open questions).
- **Palette keys:** `PL`, `DSP`, `OUT`, 36 wide, 4px apart. Each shows a 5px pip above its label (JetBrains Mono 9.5). Filled `ink` pip: palette open. Hollow 1px `sub` pip: closed.

**Key style.** 7px radius, 1px `keyBorder`, `keyFill`, `ink` content. The play/pause key is
filled with the accent, has a 1px accent border and `#0B0C0E` content. With nothing loaded it
drops back to the normal key style and shows the play icon.

Hover, pressed, focus and disabled states are not designed yet (see open questions).

## Collapsed bar

380 × 46, 10px horizontal padding, 10px gaps, vertically centred, left to right: close box,
28 × 28 artwork (4px radius), title (600) over `artist · output rate` (11px, `sub`), time
(Pixelify Sans 22 / 500), previous / pause / next as 28 × 24 keys 3px apart with 11px icons
(pause is accent-filled), expand box. A 2px accent line along the bottom edge shows progress.

## Rows, shared by all palettes

30px tall, 12px horizontal padding, 10px gaps, 1px `rowLine` below. Text is Inter 12.5 `ink`;
values and numbers are JetBrains Mono 11, usually `sub`. Palette footers are 40px with 12px
padding and 8px gaps; the right-hand note is JetBrains Mono 11 `sub`.

## Playlist palette

Six rows visible, then the footer.

- Row: track number (mono, 18 wide, `sub`), title (fills, truncates), artist (`sub`), duration (mono, 38 wide, right-aligned).
- Current track: `▶` instead of the number, 600 weight, and a row background of the accent at 34% alpha (light) or 26% (dark).
- Already-played tracks: all text `sub`.
- Footer: `+`, `−`, `···` as 28 × 24 keys, then `10 tracks · 1:27:49` on the right.

**Empty.** The rows are replaced by a drop zone inset 10px, with a 1px dashed `keyBorder`
outline and 7px radius. Centred in it, 7px apart: the six glyphs in a row (`sub`, the last one
accent), "Nothing queued" (600), "Drop files or a folder anywhere on the player." (`sub`), and
an "Add files… ⌘O" key (28px tall, 12px horizontal padding). The footer reads `0 tracks`.

## Signal palette

Six rows, one per stage, in chain order. Each row: glyph (in a 14 × 14 box, `ink`), stage name,
value, optional switch.

| Stage | Value shown | Control |
|---|---|---|
| Source | `FLAC 24/192` | None |
| Gain | `−12.0 dB` | None in the mock |
| EQ | `5 bands` | Switch; clicking the row opens the editor |
| Filter | `Sinc min‑phase ▾` | Switch; clicking the row opens the filter menu |
| Modulator | `ΣΔ 7th order ▾` | Clicking the row opens a menu (same pattern as Filter; not drawn) |
| Output | `DSD256` as an accent chip: 2 / 6 padding, 4px radius, `#0B0C0E` text | None |

A row whose editor or menu is open gets a `keyFill` background and 600 weight.

Below the rows:

- **Output rate block** (56px, padding 6 / 12 / 0, 1px `rowLine` below): label "Output rate" (Inter 10.5 / 500, `sub`), 5px gap, then a four-way segmented control: `PCM 384`, `DSD128`, `DSD256`, `DSD512`.
- **Footer:** bit-perfect switch, "Bit‑perfect", and `CPU 18%` on the right.

**Segmented control.** 24px tall, 1px `keyBorder`, 6px radius, clipped. Segments are JetBrains
Mono 10.5 with 8px horizontal padding. Selected: `ink` fill, `onInk` text. Others: transparent,
`ink` text.

**Switch.** 26 × 14 pill, 1px `ink` outline, 1px padding, 10px round knob. On: `ink` fill,
`onInk` knob on the right. Off: no fill, `ink` knob on the left.

### EQ editor

Opens in place between the EQ and Filter rows. The palette grows to 552px tall (the full height
of the cluster) and the Output palette is hidden. The editor takes all the spare height
(252px), has a `keyFill` background, 12px padding, 8px gaps and a 1px `rowLine` below.

1. **Graph** (fills, at least 100px tall; 1px `keyBorder`, 6px radius). A solid 0 dB centre line in `ink` at 25% alpha. The response curve is a 1.5px `ink` stroke; the area between curve and centre line is accent at 30% alpha. Axis labels `20`, `1k`, `20k` sit 4px above the bottom edge in the small mono style, `sub`. One handle per band sits on the curve: 10px circle, window-coloured fill, 1.5px `ink` outline. The selected band's handle is 12px, accent fill, 2px `ink` outline.
2. **Band chips** (26px tall, 4px apart, equal width): one per band labelled with its frequency (`105`, `420`, `1k`, `3.2k`, `10k`), plus a 28px `+` key. Selected chip: `ink` fill, `onInk` text. Others: 1px `keyBorder` outline.
3. **Fields** for the selected band, four equal columns 4px apart: Type (`Peak ▾`), Freq (`3.2 kHz`), Gain (`−2.0 dB`), Q (`1.40`). Each is a box with 1px `keyBorder`, 6px radius, padding 5 / 7, a label (Inter 10.5 / 500, `sub`) and a value (JetBrains Mono 11) 3px below.
4. **Status line** (11px, `sub`): `Pre‑gain −3.0 dB` on the left, `No clipping` on the right.

### Filter menu

5px padding, items 1px apart. Each item: padding 6 / 10, 8px gap, 6px radius; a 12px check
column (`✓` on the current filter); name (500) over a one-line description (11px, `sub`). The
current item has a background of the accent at 36% alpha (light) or 28% (dark), and its
description is `ink`.

| Filter | Description |
|---|---|
| Sinc · linear‑phase | Symmetric impulse, pre‑ringing |
| Sinc · min‑phase | No pre‑ringing, more post‑ringing |
| Gaussian · short | Minimal ringing, gentle roll‑off |
| Closed‑form | Long, very steep transition |

These four names are placeholders for whatever filters the audio engine really offers.

## Output palette

Three device rows as a radio group, three option rows, then the footer.

- **Device row:** 12px radio (1px `ink` circle, 6px `ink` pip when selected), device name (truncates), capability in mono `sub` (for example `768k · DSD512`).
- **Options:** "Exclusive access" with a switch; "DSD transport" with a two-way segmented control (`Native`, `DoP`); "Buffer" with a mono value (`100 ms`).
- **Footer:** a 7px accent dot, `Open · DSD256 native`, and `0 dropouts` on the right.

The mock does not show a backend picker (WASAPI / ASIO / CoreAudio / ALSA / PipeWire). That
needs a place on Windows and Linux (see open questions).

## Command palette

Opened with ⌘K (Ctrl+K on Windows and Linux). 440px wide, horizontally centred over the
cluster, 118px from the top of the mock's desktop area.

- **Input row** (46px, 14px horizontal padding, 10px gaps, 1px `rowLine` below, then 6px space): a `›` prompt in `sub`, the text field (Inter 15, no border), and an `esc` hint in the small mono style.
- **Result rows** (32px, inset 6px from the edges, 10px inner padding, 10px gaps, 6px radius): the stage glyph the command belongs to, the setting name in `sub` (104px column), the value (fills), and a right-hand hint in small mono `sub`. The highlighted row has the accent tint (36% light, 28% dark) and 600 weight.
- **Footer** (32px, 1px `rowLine` above after 6px space, small mono `sub`): `↑↓ move`, `↵ run`, and a count on the right.

The mock shows the query `dsd` matching `Output rate → DSD256 (current)`, `DSD128`, `DSD512`,
`DSD transport → DoP` and `Modulator → ΣΔ 5th order`. Every setting in the palettes should be
reachable here.

## About box

320 × 340, popover fill, standard title bar titled "About". Content is centred with 10px gaps
and 28px side padding: the six glyphs at double size in a row 9px apart (`ink`, the last one
accent), the app name (Inter 20 / 600), version (mono 11, `sub`), a one-line description
(line-height 1.45), a shareware line (`sub`), and an accent-filled OK key (28px tall, at least
84px wide). A 34px footer with a 1px `rowLine` above holds the copyright line in small mono.

Still to supply: app name, build number, year, owner, and final wording for the two lines of copy.

## Colour

All values are in `tokens.json` and `tokens.rs`.

**Accent.** Taken from the playing track's artwork. The mock's example album gives `#8DB4F0`.
The extraction method is not specified; whatever is used, the result must keep at least 4.5:1
contrast against `#0B0C0E`, because it is used for small text on the display and as a fill
under `#0B0C0E` text.

**No artwork.** The accent is `#FF7A59`, and the artwork slot shows a flat composition: a
`#FFD166` square, a 52px `#FF7A59` circle hanging off the bottom-left corner (16px left, 18px
below), and a 16px `#6CC5FF` circle 6px in from the top-right.

**Nothing loaded.** The artwork slot is an empty box with a 1px dashed `#5B6068` outline. The
title reads "Nothing playing", the subtitle "Drop a file on this window", the tag `IDLE`, the
time `--:--` in `#5B6068`. Glyphs are `#5B6068`, labels are generic (`SRC`, `GAIN`, `EQ`,
`FILT`, `MOD`, `DAC`), and there are no pulses, seek fill or seek thumb.

## Type

| Use | Family | Size / weight |
|---|---|---|
| Interface text | Inter | 12.5 / 400, 500, 600 |
| Values and numbers | JetBrains Mono | 11 |
| Small labels, hints, display tags | JetBrains Mono | 9.5, +0.04em |
| Window titles | Inter | 11.5 / 600 |
| Time readout | Pixelify Sans | 44 / 500 (22 in the collapsed bar) |

Pixelify Sans is used for the time readout only. Confirm each font's licence allows bundling
with the app before shipping.

## Platform notes

- **Background blur.** The frosted look depends on the window compositor. Where blur is unavailable, use an opaque fill instead: `#F8F8F6` in light, `#1C1E22` in dark, and `#FCFCFA` / `#24262B` for popovers.
- **Shortcuts.** The mock shows ⌘O and ⌘K. Use Ctrl on Windows and Linux. No other shortcuts are defined yet.
- **Window chrome.** Every window draws its own title bar, so all of them need to be borderless with custom drag regions on all three platforms.
- **One window or several.** Not decided. Either each palette is a real OS window (snapping is yours to implement, but palettes can go to another monitor) or the whole cluster is drawn inside one transparent borderless window (snapping is trivial, palettes cannot leave it).
- **gpui.** Nothing here has been checked against gpui's current API. The layouts are flex rows and columns of bordered rectangles; the signal-path strip, EQ graph and volume segments are the parts most likely to need custom drawing.

## Open questions

1. EQ: opens inside the Signal palette and hides Output (as drawn), or becomes a fourth snapping palette?
2. Real OS windows per palette, or one transparent window?
3. Where does the audio backend picker go on Windows and Linux?
4. Volume: dB per segment, and is there a numeric readout anywhere?
5. Gain row: is it editable in the palette, and how?
6. Modulator menu contents.
7. Hover, pressed, keyboard-focus and disabled states for keys, rows, switches and segments.
8. Drag-over state when files are dropped on the player.
9. Playlist beyond six rows: scrolling, reordering, multi-select, and what `···` opens.
10. Snapping rules: snap distance, whether palettes snap to screen edges, and what happens to snapped palettes when the core collapses.
11. Accent extraction method and what to do when the artwork's colour fails the contrast floor.
12. App name, About copy, and the app icon.
