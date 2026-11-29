# Reconnect after removing a Music Assistant player

If Music Assistant removed an offline Earph player, try connecting with Earph’s saved pairing first. Music Assistant can remove the player entry while retaining the pairing. If it also lost the pairing, enter a fresh code.

Run `./qualify BIN_DIRECTORY MUSIC_ASSISTANT_FIXTURE NEW_RESULTS_DIRECTORY` on the Linux fixture host. Supply the compiled Earph CLI, engine and credential helper in the same bin directory. Use the retained first-use Music Assistant fixture from the [desktop pairing operator](../../desktop/music-assistant-window-linux-20261128/README.md).

Each case creates a private Docker bridge, Music Assistant 2.10.12 server and Secret Service session. Its output is a virtual ALSA sink. The first case removes the offline player through Music Assistant’s configuration API. The second additionally removes the server’s pairing record to model lost trust. Both keep the same client keyring item. The normal Connect check requires an authenticated connection and the same visible player on the server.

The [observations](receipt.json) cover Linux credential storage and real Sendspin negotiation. They leave the condition of a listener’s macOS login keychain unknown.
