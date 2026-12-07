# earph-player

The gpui desktop player, built from the design handoff in [`design/handoff`](design/handoff/README.md).
A 380 × 300 core window with three palettes that snap to it: Playlist, Signal and Output.

Launch the player to start its engine or connect to the engine already using its runtime.
Use `--runtime DIRECTORY` to attach to an existing engine.
The handoff's mock album appears only through the design-review options below.

## Run

```sh
scripts/cargo-env cargo run                      # open the real player (build the engine and bridge first)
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

Choose **Open folder…** to add an album. If the playlist is closed, click **PL** to reopen it. You can also drop a file or folder onto the player.
Click **OUT** and choose your speakers or headphones. Press **Play** or Space to listen.
If you plug in headphones or a DAC while a song is playing, click **Refresh** in **OUT**.
Click the new device to continue the song there. A paused song stays paused.
Earph starts a different output quietly. You can raise its volume after switching.
Live switching currently supports local PCM playback without a device-bound profile or DSP graph.
Click a row to play it. Previous and Next move between tracks. Click the seek line to seek within a prepared PCM track.
Use the volume segments to change software volume.

For a source build, run these commands from the repository root:

```sh
cargo build --locked -p earph-engine --bin earph-engine -p earph-desktop --bin earph-player-bridge
cd crates/earph-player
EARPH_PLAYER_BRIDGE="../../target/debug/earph-player-bridge" scripts/cargo-env cargo run --locked
```

The engine executable belongs beside the bridge. By default the player looks for the bridge beside its own executable.
Set `EARPH_RUNTIME` to use a private runtime other than `~/.earph`.
Add `-- --runtime /absolute/path/to/runtime` to the last command to attach to an engine you started separately.
The engine prepares files on Play. Until it reports a duration or audible position, the player shows a dash.
Closing the attached player stops the owner and its playback, as specified by the [quit policy](../../docs/adr/0007-quit-stops-playback.md).

## Check

```sh
scripts/check            # fmt, clippy, model and layout tests, gpui window tests
scripts/check --engine   # Linux: also drive the controller and GPUI against private software output
scripts/check --design   # also compare the real player with the design, pixel by pixel
```

On Linux, `--engine` requires PipeWire, its ALSA plugin, WirePlumber with the policy profile, `wpctl`, and `aplay`.
The hotplug test starts a private software sink and records the speakers and headphones in separate files.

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

- **Live playback scope.** The player shows the owner's current queue page. Use the desktop controller for DSP setup.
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
