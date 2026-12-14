# Earph for macOS

Earph Native is a SwiftUI Sendspin receiver. Music Assistant supplies the music and manages the queue. The separate desktop controller and the CLI also support local playback.

## Listen with Earph Native

1. On an Apple silicon Mac with macOS 26 or later, unzip the preview and open **Earph Native.app**. The preview is ad-hoc signed and unnotarized. [Download Earph Native](https://artifacts.folk-fujita.ts.net/a/earph-progress/view)
2. Earph reads the pairing saved on this Mac. On first use, enter the Music Assistant IP, choose **Pair and Join**, and enter the one-time code in Music Assistant. For a custom Sendspin port, enter `IP:port` or `[IPv6]:port`.
3. If Earph asks for an output, select your speakers, headphones, or DAC and choose **Use and Join**.
4. In Music Assistant, select Earph as the player and start a track. Earph shows the title, artist, album, artwork and clock as the server supplies them.

Earph tries the saved pairing when you open the app. **Waiting for music** means the receiver has joined. **Leave** disconnects the receiver. **Join** uses the saved pairing again.

Open the Music Assistant menu above the artwork to leave or change the pairing.
To change outputs during playback, leave the session, choose the device beside the volume slider, then join again.
Mute and volume affect Earph’s output. **Stop on server** affects the Music Assistant group.

The native receiver requests the Sendspin controller role on Join and retry.
Music Assistant decides which controls are available. Space toggles playback. Command-Left and Command-Right skip tracks.
Drag the track clock to seek when the server allows it. The queue stays in Music Assistant.
The player waits for the server to confirm shuffle and repeat.

Click the format below the album to open **Signal**. **Rate match** compares received and output PCM rates only.
The server does not report the original file format or its processing chain.
Timing measures local scheduling error. The spectrum and channel meters measure accepted audio before the DAC.
Open **Technical details** for the full signal report.

If the server forgot this Mac, open **Music Assistant Settings → More options → Pair again with this server**. If an older pairing lacks an address, enter the IP once. Earph remembers it for later launches.

After an app update, macOS may ask you to approve the credential helper. Click **Allow Access…** when Earph asks. If macOS reports a locked keychain, unlock it in Keychain Access and retry. A previously selected custom keychain is available under **More options**.

Closing the receiver quits its engine. Earph Native keeps its settings in the existing `~/.earph-native` runtime. Set `EARPH_RUNTIME` to use a different private directory.

## Play a local file in the desktop controller

1. Choose **Open…** or press Command-O to add audio files.
2. Choose **Play** in the toolbar. An empty selection starts the first queued file.

Earph connects automatically. Play prepares the file and starts sound through an approved output.
Before first playback, **Set Up Audio…** opens the output picker.
Choose a device, select it, and approve audio for that output.
Changing the output requires fresh approval. Play never grants that approval itself.

The toolbar keeps Play/Pause, Stop, Mute, and ordinary volume controls visible.
The volume control respects the observed cap and retains the configured ramp.
Mute and Stop cancel an unfinished Play action.
Play preserves the observed volume level.
Connection details, runtime paths, and exact observations sit under **Advanced**.
If you set `EARPH_RUNTIME` when launching the app, it uses that private directory.
Use the same setting for the CLI to control the same owner.
Without the setting, the Mac app uses `~/.earph`. Run `earph --runtime ~/.earph status` to inspect that owner.

Quit stops playback and shuts down the Engine. Closing the window quits Earph.
Earph offers no background playback. See [the quit decision](../docs/adr/0007-quit-stops-playback.md).
If the Engine does not confirm within five seconds, Earph still exits.

For interface updates during playback, launch with `open -n ~/Applications/Earph.app --args --attach-only`.
This mode connects to the existing Engine.
Quitting any attached Earph window stops that Engine. If that connection fails, it reports the error without starting another Engine.
Ordinary launches keep automatic Engine startup.

Open **Signal** during playback to see the track format and the format Earph sends to Core Audio.
For a matching output rate and layout, standard local playback can use an Audio Unit. Pause and Resume then preserve the exact source frame.
For other formats, System output can use macOS conversion. Profiles with explicit Low Latency limits keep those limits.
The default buffer holds 4,096 frames. The period is 64 frames.
Keep explicit buffer choices when they suit the selected output.

## Receiver release status

Earph Native ships on its own schedule as a Music Assistant PCM receiver. The available Apple silicon download is a preview. The standalone engine tracks direct DSD output separately under PLAY-07. [Release tracks and outstanding checks](../docs/superpowers/plans/2026-11-21-release-completion.md#release-tracks)

## Build and check

On a Mac, build and test Earph Native with a fresh output directory:

```sh
scripts/build-macos-desktop --listener --check --output "$PWD/target/native-listener"
```

The script builds the Rust engine and generates the UniFFI bindings used by Swift.
To package the native build, run:

```sh
scripts/package-macos-listener --build "$PWD/target/native-listener" --output "$PWD/target/Earph-Native.zip"
```

Check the dependency inventory in the build checkout before sharing a preview.

```sh
cargo run --quiet --locked -p earph-harness -- dependency-check --inventory docs/dependency-lock.json
```

If a Cargo feature changed, regenerate the inventory and rebuild the ZIP. The package includes those feature selections.

The preview ZIP carries its dependency inventory, license notices, and original MPL source archives in the app’s Resources folder.
The matching source revision carries the CycloneDX bill of materials.
For installation and rollback testing, build the separate [schema-2 native package](../docs/native-packaging.md).
The [pairing preview inventory](../docs/evidence/packaging/macos-pairing-preview-20261128/qualification.json) identifies the files and code examined in that download.

Omit `--listener` from the build command to build the full desktop controller.

Run the native control contract without the Engine:

```sh
swiftc -parse-as-library -warnings-as-errors -framework AppKit -framework SwiftUI \
  macos/Sources/Earph/NativeTextEditor.swift macos/Tests/NativeControlsTests.swift \
  -o /private/task-output/native-controls-tests
/private/task-output/native-controls-tests
```

The tests create a private named pasteboard.
They never read or write the general clipboard.
