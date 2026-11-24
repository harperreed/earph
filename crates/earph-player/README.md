# earph-player

The gpui desktop player, built from the design handoff in [`design/handoff`](design/handoff/README.md).
A 380 × 300 core window with three palettes that snap to it: Playlist, Signal and Output.

This crate is the interface only. It does not play audio yet.
The engine is not wired in, so the real application starts empty.
The handoff's mock album appears only through the design-review options below.

## Run

```sh
scripts/cargo-env cargo run                      # the real player: empty
scripts/cargo-env cargo run -- --view cluster    # the handoff's mock album, all palettes open
scripts/cargo-env cargo run -- --help            # every design-review option
```

`--view` accepts the handoff's own state names: `cluster`, `core`, `empty`, `shade`, `eq`, `menu`, `cmd`, `about`.
Add `--appearance dark`, `--art none`, or `--desk` to draw the handoff's mock desktop behind the windows.

The crate has its own `[workspace]` and `Cargo.lock`.
gpui's dependency tree stays out of the engine workspace and its dependency inventory.

If the host lacks `libxkbcommon` linker files, Xvfb, Openbox, xcompmgr or xdotool, extract their packages
somewhere and set `EARPH_PLAYER_TOOLS` to the directory that holds `root/usr`.

## Check

```sh
scripts/check            # fmt, clippy, model and layout tests, gpui window tests
scripts/check --design   # also compare the real player with the design, pixel by pixel
```

## Layout of the code

| Path | Purpose |
|---|---|
| `src/model.rs` | Presentation state, every displayed string, and the `Action`s that change state. No gpui types. |
| `src/layout.rs` | Where each window, menu and dialog sits inside the host window. |
| `src/demo.rs` | The handoff's mock content and its eight screen states. |
| `src/artwork.rs` | Rasterises the artwork slot's flat compositions. |
| `src/ui/` | gpui views: `parts` (shared pieces), `core`, `palettes`, `overlays`, `theme`. |
| `design/handoff/` | The design package as delivered. `tokens.rs` is compiled in as `crate::tokens`. |
| `design/pixel-budget.txt` | How many pixels each state may differ from the design reference. |

Every control changes state through `Player::apply(Action)`.
The command palette runs the same actions, so a new setting needs one `Action` and one command entry.

## Design verification

The handoff has no screenshots, so `scripts/check --design` makes its own reference:

1. `scripts/render-design-reference.mjs` expands `design/handoff/source/Player.dc.html` to static HTML
   and renders each state with headless Chromium, using this crate's font files.
2. `scripts/capture-design-states` runs the real player in each state on a private Xvfb display.
3. `scripts/compare-design-states` counts pixels that differ by more than a 12% colour distance.

At the last measurement only glyph and edge antialiasing differed.
No border, fill, shape or position showed in the diff images.
Inspect `target/design-diff/<state>-diff.png` and `<state>-pair.png` after a run.

Both sides use the handoff's opaque fallback fills.
The player cannot blur its own mock desktop, so the frosted material is not pixel-checked.

## Decisions on the handoff's open questions

- **One window (question 2).** The whole cluster is drawn inside one transparent borderless window.
  Wayland does not let an application position its windows, so real snapping windows cannot work there.
  Each palette is still a separate view function, so hosting them in separate OS windows later is a hosting change.
- **EQ (question 1).** As drawn: it opens inside the Signal palette and hides Output.
- **Volume (question 4).** Provisionally 4 dB per segment, so five lit segments read −12 dB as in the mock.
- **Command matching.** A row matches when its value matches the query, or when its setting matches and
  choosing it would change something. This reproduces the mock's `dsd` results.

## Known deviations and gaps

- **Not wired to the engine.** Transport, seek, files, devices and DSP settings change interface state only.
  `Add files…`, `+`, `−`, `···`, the EQ `+` key and the EQ fields have no behaviour yet.
- **Letter spacing.** gpui 0.2.2 has none. The 0.04em small-label tracking is reproduced with fixed cells.
  The ±0.01–0.02em tracking on titles and the time readout is not; it moves text by under 2px.
- **Seek position.** The mock draws 40%; the player draws the real 134 s / 337 s, one pixel left of it.
- **Transparent margin.** The host window keeps a 60px transparent margin for shadows.
  Clicks in that margin do not reach the windows behind the player.
- **Frosted material.** Used by default on macOS only. It is not yet checked on a real compositor.
- **Borderless window.** Not yet seen on a real desktop. On the private Xvfb display gpui found no
  compositing-manager selection and fell back to server-side decorations, so Openbox drew a frame.
- **Hover, pressed, focus and disabled states** are not designed yet (question 7) and are not drawn.
- **Accent from artwork** (question 11) is not implemented; the two accents from the handoff are used.
- **About copy.** The name, version and copyright line replace the handoff's placeholders and need sign-off.
- **Fonts.** Inter, JetBrains Mono and Pixelify Sans are bundled under the SIL Open Font License.
  Their licence texts are in `assets/fonts`.
