# ARM64 Room receives a Music Assistant queue

The released ARM64 Room package played two generated tracks from Music Assistant 2.10.12. Music Assistant issued Next. On the same connection, Room changed its title, artist and cover. Its play position advanced for both tracks. After the operator chose Leave through the HTTPS API, Room reported idle and the capture stopped growing.

| Queue position | Room metadata | Room play position | Frequency in both captured channels |
| --- | --- | --- | --- |
| 0 | Moss Circuit · Grove Quartet | 628–1,613 ms | 303 Hz |
| 1 | Violet Arc · Wren Duo | 221–1,210 ms | 506 Hz |

Two fresh guests completed the sequence. The second run supplied the [receipt](receipt.json) and two [quarter-second stereo excerpts](windows.flac). The excerpts are adjacent in the archive. Their original frame offsets appear in the receipt.

## Protocol

1. Boot the [release package](../README.md) under QEMU TCG with four Cortex-A72 vCPUs and an ALSA file output. Run Room as UID 1000 with a private Debian ARM64 D-Bus and GNOME Keyring session collection.
2. Start the pinned Music Assistant image on an internal Docker bridge with a fresh data directory. Configure its filesystem provider with synthetic FLAC tracks and covers. Run the guest with restricted user networking and no default route. Forward only the test server and fixture control channel.
3. Read the Room access link inside the guest. Verify the TLS certificate fingerprint. Submit the key to `POST /api/login` and use the resulting cookie for all Room requests.
4. Confirm `GET /api/outputs` lists `room_capture`. Call `POST /api/join` with the name `Arm Room`, the isolated server address and that output.
5. On the server, select the newly connected player and call `provider.start_pin_pairing(player_id)`. Read the temporary code from the authenticated Room state. Submit it with `provider.submit_pin(player_id, code)` and wait for Music Assistant to confirm pairing.
6. Start the queue through `mass.player_queues.play_media(..., QueueOption.REPLACE)`. Read Room metadata and progress from `GET /api/room`. Fetch the current image from `GET /api/cover` with its cover ID and scope. Decode the PNG and compare its RGB hash with Music Assistant’s transmitted artwork.
7. After capturing the first title and tone, call `mass.player_queues.next(pid)` on the server. Repeat the observations. Compare the connection object and counters on Music Assistant. Compare the packaged owner's owner ID and session ID before and after Next.
8. Post `/api/leave`. Check that the Room player reports idle. Read the ALSA capture size again after 750 ms. Both reads reported 1,459,544 bytes.

For each track, the guest retained 12,000 frames of interleaved 48 kHz signed 16-bit stereo. The verifier measures the energy at each track’s frequency in each channel. It also decodes the existing wire PNGs. Their RGB hashes match both the server’s transmissions and the guest’s HTTPS cover responses. [Shared synthetic artwork](../../../sendspin/linux-ma-track-changes-20261208/art)

From this directory, run `ruby verify.rb` with FFmpeg available. The guest reported a server-clock anchor and classified timing as unqualified. Speaker timing, physical Raspberry Pi hardware, a physical DAC, interactive phone use, systemd and boot-persistent keyring behavior remain unmeasured.

A separate Linux build from revision `725819fb` also paired, joined, played and left through Room HTTPS. Music Assistant issued Next. Both captured channels matched 303 Hz before Next and 506 Hz afterward. The local package and all four guest executables have recorded SHA-256 digests. The Rust binaries reported a dirty build tree. This package was built for this test. [Local candidate measurements](local-candidate-725819fb.json)
