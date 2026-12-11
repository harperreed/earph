# Late Sendspin delivery to one of two Linux receivers

Both Earph receivers joined one synthetic server through separate authenticated connections. Each wrote 48 kHz stereo PCM to its own ALSA file device. A silent warm-up advanced the startup gain ramp. The server then cleared the stream and gave both receivers the same 19,200 frames with identical timestamps. The server issued every chunk for A ahead of its target timestamp. The server held B's first chunk until at least 43 ms past its target and then sent the backlog in timestamp order. After a second clear, it delivered a different 19,200-frame pattern on time to both receivers.

| Trial | Minimum lead to A, ms | First chunk late to B, ms | B dropped counter | Missing leading frames in B | A frames captured | Frames after next clear, A/B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 198.851 | 44.684 | 2,473 | 2,473 | 19,200 | 19,200 / 19,200 |
| 2 | 198.813 | 44.641 | 2,333 | 2,333 | 19,200 | 19,200 / 19,200 |

For each captured nonzero frame, the probe reads the stereo marker and records its original position. The verifier rebuilds both files from the surviving source ranges and silent frames. It checks their complete SHA-256 hashes and compares the observed missing prefixes with the owners’ frame counters. Both owners returned to awaiting stream with zero reconnects, underruns and resyncs. B's late-chunk counter stayed zero. The scheduler tracks that counter on an already locked timeline. A late initial anchor charges the dropped-frame counter.

The two ALSA file devices share one host. The measurements establish digital output and counter behavior for a late anchor. Physical presentation timing, independent clock drift and AC-17 qualification remain open. The binaries reported a dirty build at b03e3f83. The running engine's declared source-input digest matches checkout ad55b7c6, which includes the transport change.

## Verify or replay

From this directory, verify the retained captures with the following commands.

```sh
ruby verify.rb trial-1.jsonl
ruby verify.rb trial-2.jsonl
```

Use the same six arguments and prerequisites as the [paired-receiver fixture](../paired-receivers-linux-20261211/README.md). The launcher stages the original fixture setup and reuses its supervised, network-isolated container. Choose a fresh directory for each live run.

```sh
./replay "$LOCAL_IMAGE" "$PRODUCT_DIR" "$SENDSPIN_CLI_TEST" "$PEER_VENV" "$UV_BINARY" "$NEW_RUN_DIR"
```

The initial exploratory run exposed the startup gain ramp in both captures. Its raw marker check failed because it expected unchanged amplitudes immediately after unmute. Both retained trials warm up on silence before the measured clear. The source and observed samples agree across the entire capture in both trials.
