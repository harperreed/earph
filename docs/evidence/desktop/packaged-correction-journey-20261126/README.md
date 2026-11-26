# Packaged Ubuntu desktop correction and network playback

Use the uninstalled Ubuntu package identified by manifest SHA-256 `0b0c55ef7bfb2f21718e4a873662f58b33b4a7117d1023be8b3c5c2d4019f0df`. Both launchers reject changed executables. Each results directory must be new.

Run `./check-window DISPLAY_IMAGE PACKAGE_DIRECTORY NEW_RESULT_DIRECTORY` with the private Ubuntu 24.04.5 Xvfb image `sha256:b3731355be09f9a97fd8c0a6365090f9cd36a321df8d27a432ecaa1c6ce939d1`. The first-launch leg selects an ALSA file-to-null route and opens a generated local track. It imports an AutoEq source, applies a plain profile and then the correction profile, reads the compiled graph and signal path, and explicitly approves playback. The source is silent. Read-only observations, action bounds, screenshots and captured-byte counts go in the results directory.

The existing [packaged local playback operator](../packaged-local-playback-20261126/README.md) covers recovery from a missing output, explicit selection of a replacement and exact patterned PCM. It used the same archive and a separate empty runtime.

Run `./check-network DISPLAY_IMAGE PACKAGE_DIRECTORY RETAINED_GUI_JOIN_FIXTURE NEW_RESULT_DIRECTORY` to exercise the separate preconfigured-network case. Supply the fixture from the [Linux Sendspin GUI qualification](../configured-sendspin-join-linux-20261126.json). The launcher checks its unchanged orchestrator, server driver, generated FLAC and D-Bus configuration. It needs the cached Music Assistant 2.10.12 and synthetic owner-fixture images recorded there. It replaces all Earph products with the packaged executables. The fixture prepares a private paired owner and consented software sink before the operator clicks Join, Leave, rejoin and Leave through the packaged window. Pairing, store setup and output approval in this leg belong to the fixture. The GUI connects only to the shared test Unix socket.

The network fixture stages a copy of the archived orchestrator. It changes only the temporary directory's parent so the socket and lock use the results filesystem. Allow space and quota there for the operator's UID. The original host temporary directory accepted empty files but returned EDQUOT on writes.

The network fixture uses an isolated internal Docker bridge, empty private stores and no published ports. The display container has no network, host display, host audio, GPU or host bus. The first-launch leg uses no networking. Keep retained raw files private and copy only reviewed observations into a portable receipt.
