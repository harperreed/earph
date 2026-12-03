# Check the receiver

Run `scripts/check-room` on Linux for the Go race tests, native IPC tests and PCM filter checks. The script builds the Rust helpers first.

The browser test uses the same Playwright installation as the progress dashboard. From the repository root, build the service and run the test with a local Chrome executable.

```sh
(cd appliance && go build -o ../target/debug/earph-room .)
EARPH_BIN="$PWD/target/debug/earph" EARPH_ENGINE="$PWD/target/debug/earph-engine" \
  node appliance/tests/browser.mjs "$PWD/target/debug/earph-room" /path/to/chrome
```

The pairing test uses the pinned Python dependencies in `scripts/sendspin-loopback/peer-requirements.txt`. It opens a temporary server on the test machine’s private IPv4 address. It creates a disposable GNOME keyring. Run it on Linux with D-Bus and GNOME Keyring installed.

```sh
uv run --with-requirements scripts/sendspin-loopback/peer-requirements.txt \
  appliance/tests/pair-room.py --host "$TEST_LAN_IP" --bin "$PWD/target/debug"
```

Run `appliance/debian/test-install --disposable-vm` as root inside a fresh systemd VM after installing the package. It checks the HTTPS controls and the saved identity after a service restart.
