# Earph for macOS

Earph Native is the SwiftUI music player. The desktop controller also uses SwiftUI and provides the full setup and diagnostic screens.
Both use the same Rust engine for the queue, output, volume, and playback.

## Listen with Earph Native

On Apple silicon with macOS 26 or later, choose **Download Earph Native for Mac** on the [Earph downloads page](https://artifacts.folk-fujita.ts.net/a/earph-progress/view). Unzip the download and open **Earph Native.app**.
This preview is ad-hoc signed and unnotarized. [Local playlist](../docs/evidence/desktop/macos-listener-design-20261201/local-1280-light.png) · [Music Assistant](../docs/evidence/desktop/macos-listener-design-20261201/server-1280-dark.png) · [Compact window](../docs/evidence/desktop/macos-listener-design-20261201/local-420-dark.png) · [Preview checks](../docs/evidence/desktop/macos-listener-design-20261201/verification.json)

On first launch, Earph selects the Mac’s default sound output before you load a track. Later launches keep your saved choice.
Choose a device under **Output** in the sidebar. In a narrow window, use the output picker at the top. You can also use **File → Choose Output…**. Selecting the device approves it for playback.
Choose **Add folder…** or drop an album folder onto the window. Press **Play** to start the music.
The default window shows the playlist between the sidebar and the artwork and signal inspector. Use the inspector button to give the playlist more room. Filter the list to find a track. A narrow window shows titles and artists below the transport.
The local track catalog currently supplies title and artist. Local Album cells stay empty until the catalog supplies an album tag.
The Volume slider shows Earph’s gain in decibels. Drag it to preview the level and release to apply it.
If you connect headphones during a song, open **Output**, click **Refresh**, and choose them.
In the inspector, follow **Input → Processing → Output**. In a narrow window, click **Signal**. Each processing step appears in order.
For Music Assistant, Input shows the format Earph receives. Output names the selected device.
Expand **Technical details** for the original recording and device formats when available.

Choose **Join Music Assistant** in the player or the File menu. On a narrow window, choose **Join**. To inspect pairing separately, open **File → Music Assistant Settings…**. In the full operator, open **Connect → Music Assistant**. Earph looks up saved pairings in your login keychain. If you previously used another keychain, choose it once under **More options**.

After an app update, macOS may ask you to approve the new credential helper. If Earph shows **Allow Keychain Access…**, click it. In the macOS dialog for the Earph item, choose **Always Allow** to let playback reconnect in the background. Earph then loads your saved server and address. If Earph reports that the keychain itself is locked, unlock it in Keychain Access and click **Retry**.

For first-time setup, enter the Music Assistant server’s IP. For a custom Sendspin port use `IP:port`, or `[IPv6]:port`. Earph supplies the default port (8927) and path. Choose **Pair with Music Assistant** and enter Earph’s one-time code in Music Assistant’s player setup. Earph remembers the address when pairing succeeds. If an earlier build saved only the identity, enter the IP once and choose **Save server address**. If you removed Earph from the Music Assistant player list, reconnect with the saved pairing first. Music Assistant can recreate the player. If Music Assistant also forgot the pairing, open **More options → Pair again with this server** for a fresh code.

Join uses your saved pairing and the approved output. After relaunch, **Join on Vestri**, for example, also confirms that device for this session. If switching would stop a local track, Earph asks first.
If your saved DAC is missing or the output needs approval, choose the connected device you want. Join then continues.
Earph keeps the output silent while connecting. When it is ready, music plays at the selected level unless you or the server chose mute or silence.
Select Earph as a player in Music Assistant and play a track.

While joined, Earph shows the title, artist, album, artwork and clock that the server supplies.
It requests a 256 × 256 album cover from Music Assistant. For local files, the player preserves embedded artwork up to 680 pixels on its long edge when it fits the cover size limit. [Same sleeve in the previous and updated Mac apps](../docs/evidence/desktop/macos-cover-detail-20261201/album-sleeve.png)
The blurred cover colors the background while a track plays. Reduce Transparency uses an opaque backing. Increase Contrast uses the plain window background.
Between tracks, **Waiting for music** means Earph is still connected. If playback fails, the player shows the available reason and a shortcut to Music Assistant settings.
Click **Leave** to return to your local playlist.
Double-click a local row to play it, or press Space to play or pause.
The waveform marks the playing track. To switch tracks, select another row and press Play.
To remove an entry, select its row and click **Remove track** at the foot of the playlist. Its audio file stays on disk.

Earph Native uses `~/.earph-native` for its queue and settings. Closing its window quits its engine.
Set `EARPH_RUNTIME` to use a different private directory.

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
