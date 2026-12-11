# Two Linux Sendspin receivers across a stream clear

Two Earph processes joined the same synthetic Sendspin server using distinct fixture identities. Each receiver opened its own stereo ALSA file output. Both connections used the repository's pinned Python handshake and clock responder. Each owner reported its build through the diagnostics API.

The server sent each receiver the same 48 kHz, 16-bit little-endian PCM and the same target timestamps. Each segment began with 4,800 silent frames, followed by a 24,000-frame stereo pattern. The server used 1,200-frame chunks and a nominal 300 ms lead. It delayed every fourth chunk to receiver B by 12 ms, starting at chunk index 2. The server cleared the first stream after its pattern had played. It then sent the second segment and ended the stream.

The observations contain each link's actual issue delay, selected owner state, marker indices and whole-file digests. Both files can be reconstructed byte for byte using only the source patterns, marker indices and zero fill. Each capture starts when its own output opens. Subtracting its two marker indices removes that file's arbitrary starting point.

The ALSA file outputs share a host and write through null slaves. They supply no common presentation timestamp or independent DAC clock. The receipts measure digital sample positions. Long-run drift, a latency or FIR change, a genuinely late chunk, underrun recovery, protocol timing bounds and acoustic alignment remain open.

## Recorded file indices

| Trial | B minus A before clear, frames | B minus A after clear, frames | B minus A marker interval, frames |
| --- | ---: | ---: | ---: |
| 1 | 10 | 62 | 52 |
| 2 | −11 | −10 | 1 |

Each of the four captures contains both complete patterns exactly once. The interval differences correspond to 1.083 ms and 0.021 ms of nominal 48 kHz file content. They measure differences in the amount of captured audio between marker starts. Both owners reported zero dropped frames, underruns, late chunks, resyncs and reconnects across each clear.

## Verify the retained observations


Run these commands from this directory. Each command regenerates the two complete PCM byte sequences and compares their SHA-256 hashes.

```sh
ruby verify.rb trial-1.jsonl
ruby verify.rb trial-2.jsonl
```

## Replay with live processes

Use a Linux host with Docker, Ruby, uv, and a merged `/usr` layout. Supply a local Linux Docker image with a compatible loader and merged `/usr` links. The replay mounts host executables and libraries read-only. It starts one isolated network namespace with a loopback alias, creates two private runtimes, and caps each capture file at 12 MiB. The container and its generated raw captures are released on exit.

Supply a directory containing `earph` and `earph-engine`, plus the `sendspin_cli` integration test executable. The latter provides the repository's synthetic credential helper. To build them from the repository root, use the following commands. The second command prints the executable path.

```sh
cargo build --locked -p earph-engine --bins
cargo test --locked -p earph-engine --test sendspin_cli --no-run
```

Prepare a Python environment using the host system interpreter or supply an existing matching environment. Pass the uv executable itself. For the retained runs the host interpreter was `/usr/bin/python3`.

```sh
uv venv --python /usr/bin/python3 "$PEER_VENV"
uv pip install --python "$PEER_VENV/bin/python" --require-hashes -r scripts/sendspin-loopback/peer-requirements.txt
```

From the evidence directory, run the following with your local paths. Choose a new output directory for the build hashes, image ID, and observations. The launcher enters the repository's supervised test workspace for its disk-backed PCM files. The sample offsets vary across runs.

```sh
./replay "$LOCAL_IMAGE" "$PRODUCT_DIR" "$SENDSPIN_CLI_TEST" "$PEER_VENV" "$UV_BINARY" "$NEW_RUN_DIR"
```
