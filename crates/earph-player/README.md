# earph-player

The gpui desktop player, built from the design handoff in [`design/handoff`](design/handoff/README.md).
A 380 × 300 core window with three palettes that snap to it: Playlist, Signal and Output.

Start with `--runtime DIRECTORY` to control an existing local engine. Without a runtime the player opens empty.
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

## Play local files

Start or attach the desktop controller to a private engine runtime. Select and approve the output in that controller.
Keep the engine running. From the repository root, build its player bridge:

```sh
cargo build --locked -p earph-desktop --bin earph-player-bridge
cd crates/earph-player
EARPH_PLAYER_BRIDGE="../../target/debug/earph-player-bridge" scripts/cargo-env cargo run --locked -- --runtime /absolute/path/to/runtime
```

For an installed player, put `earph-player-bridge` beside the player executable.
Use Add files, +, or Cmd/Ctrl+O to choose one file. Drop one file or folder to append it.
Press Play or Space to start the displayed track. Click a row to play it.
Previous and Next target the adjacent displayed track. Click the seek line to seek a prepared PCM track.
Volume changes use the engine's guarded software volume control. Output selection and DSP configuration use the desktop controller.
The engine prepares files on Play. Until it reports a duration or audible position, the player shows a dash.
Closing the attached player stops the owner and its playback, as specified by the [quit policy](../../docs/adr/0007-quit-stops-playback.md).

## Check

```sh
scripts/check            # fmt, clippy, model and layout tests, gpui window tests
scripts/check --engine   # Linux: also drive the controller and GPUI against private software output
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

In the design views, controls change state through `Player::apply(Action)`.
For a live owner, transport and queue edits use its existing desktop controller through private process pipes.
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

- **Live playback scope.** The player shows the owner's current queue page. Use the desktop controller for output and DSP setup.
  Embedded artwork, tags, multiple-file selection, queue removal and DSD seeking are pending.
- **Letter spacing.** gpui 0.2.2 has none. The 0.04em small-label tracking is reproduced with fixed cells.
  The ±0.01–0.02em tracking on titles and the time readout is not; it moves text by under 2px.
- **Seek position.** The mock draws 40%; the player draws the real 134 s / 337 s, one pixel left of it.
- **Transparent margin.** The host window keeps a 60px transparent margin for shadows.
  Clicks in that margin do not reach the windows behind the player.
- **macOS material.** The panels use translucent fills. The clear host leaves the desktop visible between them. macOS backdrop blur would cover the whole host.
- **Linux window decorations.** On the private Xvfb display gpui found no
  compositing-manager selection and fell back to server-side decorations, so Openbox drew a frame.
- **Hover, pressed, focus and disabled states** are not designed yet (question 7) and are not drawn.
- **Accent from artwork** (question 11) is not implemented; the two accents from the handoff are used.
- **About copy.** The name, version and copyright line replace the handoff's placeholders and need sign-off.
- **Fonts.** Inter, JetBrains Mono and Pixelify Sans are bundled under the SIL Open Font License.
  Their licence texts are in `assets/fonts`.
