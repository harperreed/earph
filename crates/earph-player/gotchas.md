# earph-player gotchas

Verified against gpui 0.2.2 on Linux. Recheck each entry when the gpui pin changes.

- gpui floors glyph baselines to whole pixels; a browser rounds the ascent.
  Use the `line` helpers in [the theme](src/ui/theme.rs) for single-line text, or some faces sit 1px high.

- `ml_auto` in a flex row with `gap` misplaces the gapped siblings.
  Use `pushed_right` from [the shared parts](src/ui/parts.rs) instead of an auto margin.

- The layout engine rounds every element to whole pixels.
  Fractional widths only survive as cumulative positions, which is how the tracked small text works.

- `overflow_hidden` clips to a rectangle, never to rounded corners.
  Give a child its own corner radius when it touches a rounded edge, as the segmented control does.

- `VisualTestContext::debug_bounds` keeps the last bounds of elements that are no longer drawn.
  Assert presence with bounds and absence through the model or `Layout`.

- On X11, gpui presented no frames to Xvfb until a window manager and a compositor were running.
  [The capture script](scripts/capture-design-states) starts Openbox and xcompmgr for that reason.

- Headless Chromium on Linux rounds glyph advances to whole pixels unless hinting is off.
  [The reference renderer](scripts/render-design-reference.mjs) passes `--font-render-hinting=none`.

- gpui's transitive `xattr 0.2.3` needs the pinned `libc`/`mio` pair in `Cargo.lock`.
  The lockfile started from a known-good gpui 0.2.2 resolution; do not run a blanket `cargo update`.
