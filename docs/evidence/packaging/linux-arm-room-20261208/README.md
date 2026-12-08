# Earph Room arm64 release package

On December 8, 2026 UTC, the packaged receiver served HTTPS in an emulated ARM64 Linux guest. After a receiver restart, its API accepted the same session cookie. The packaged player wrote 48,000 stereo frames to a virtual ALSA file output. Every frame had a nonzero left sample and an opposite right sample.

The input was `earph-room_0.1.0-1_arm64-1eaaa61d.deb`, the ARM download in the [progress dashboard](../../../../dashboard/index.html). Its SHA-256 was `1eaaa61dc580ea141283c90e2f8f1db9ba312120eef28e8ae9a249144204d309`. The package metadata reported `earph-room`, version `0.1.0-1`, architecture `arm64`. Three executable hashes matched between the Debian data archive and the booted initramfs.

| Packaged executable | SHA-256 |
| --- | --- |
| /usr/bin/earph-room | de3aa4e7017589164a9da6f4ac74389dfc5f5ac18b2e83443a72fe6e04fbc05c |
| /usr/lib/earph-room/earph | 717dcab248b240f07e22a41f66baea4db4eb6abe87b389921a7387a75711945e |
| /usr/lib/earph-room/earph-engine | 11890f22cb3e025324bee9fbb3affbf0059ab95a51be76460ef1cfb57651594c |

## Observations

- Two calls to `earph-room access` returned the same fragment key and certificate fingerprint. The probe verified the peer certificate against that fingerprint on its HTTPS connections.
- The homepage returned HTML with HTTP 200. An anonymous request for room state returned 401. After login, the state returned 200 with player and settings fields. The output list included `room_capture`.
- The probe stopped the service with SIGTERM, restarted it with the same state directory and read room state with the existing cookie.
- In a separate runtime, `earph-engine owner` reported ready. The CLI reported idle with no error. The owner exited successfully after `earph quit`.
- The CLI played a generated one-second, 48 kHz stereo WAV at −24 dB through `room_capture`. The captured PCM hash matched in both receipts. [Independent boot](serial.txt) · [Rebuilt guest](replay-serial.txt)

The guest used QEMU 10.2.1 with TCG, a Cortex-A72 CPU model, Debian kernel 6.12.117, BusyBox init and UID 1000. Loopback connected the probe to the receiver. The guest had no network adapter or physical sound device. This run leaves physical Raspberry Pi behavior, audible output, timing, systemd, package installation hooks, keyring and Music Assistant streaming unmeasured.

## Replay

Use a Linux host with Go, GNU cpio, gzip, dpkg-deb, GNU coreutils and qemu-system-aarch64. Go 1.27.4 built the probe in these runs. Place the four Debian runtime packages in a directory named `runtime`. Use these versions to match the receipts.

| Debian package | Version | Architecture |
| --- | --- | --- |
| libc6 | 2.41-12+deb13u5 | arm64 |
| libgcc-s1 | 14.2.0-19 | arm64 |
| libasound2t64 | 1.2.14-1+deb13u1 | arm64 |
| libasound2-data | 1.2.14-1+deb13u1 | all |
| busybox-static | 1:1.37.0-6+b9 | arm64 |
| linux-image-6.12.117+deb13-arm64 | 6.12.117-1 | arm64 |

Run the commands below from the evidence directory. Supply the downloaded Room, kernel and BusyBox package paths. The last argument must name a fresh directory. The [replay script](replay) checks the Room checksum, extracts the packages without installing them and boots the probe. Set `QEMU` to an absolute executable path if needed.

```sh
./replay ./earph-room_0.1.0-1_arm64-1eaaa61d.deb ./runtime \
  ./linux-image-6.12.117+deb13-arm64_6.12.117-1_arm64.deb \
  ./busybox-static_1%3a1.37.0-6+b9_arm64.deb ./arm64-result
cat ./arm64-result/serial.txt
```

The [guest probe](probe.go) contains the exact CLI arguments and HTTPS assertions. A passing run prints `EARPH_ARM_GUEST_EXIT=0`. The access key, session cookie and TLS private key stay inside the disposable guest.

The replay retains the serial transcript and removes its extracted guest, initramfs and private Go build files on exit. To inspect the generated guest files, set `EARPH_KEEP_REPLAY_ARTIFACTS=1` before starting the replay.

To check interrupted builds, run `./check-build-interruption` with the same four package arguments. It uses Linux `ps` to detect an active Go compiler, sends TERM to the replay and checks both temporary directories.
