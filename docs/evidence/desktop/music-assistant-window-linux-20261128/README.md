# Pair Music Assistant from the Ubuntu window

Run `./check-window PACKAGE_DIRECTORY RETAINED_MUSIC_ASSISTANT_SETUP_FIXTURE NEW_RESULT_DIRECTORY`. Use the unpacked release package identified in the [window receipt](../music-assistant-window-linux-20261128.json). On Linux, extract the archive with `tar -xzpf ARCHIVE --no-same-owner -C NEW_DIRECTORY` to preserve the package modes.

The retained fixture is the private Music Assistant setup directory used for the [Linux helper qualification](../music-assistant-code-linux-20261128.json). Supply its `fixture.py`, `image-id` and `case/ma_queue.py`. The runner checks those files and each packaged product before starting. It reuses the locked Music Assistant 2.10.12 image, the synthetic Secret Service and the Ubuntu Xvfb image.

The window handles pairing, canceling, choosing a stored server, starting the configured player, approving an output and joining. The server submits the code through its own player setup form. A private FIFO carries the digits. The runner retains stage names and public state. It captures no screenshots.
