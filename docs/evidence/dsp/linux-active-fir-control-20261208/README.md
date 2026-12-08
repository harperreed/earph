# Linux control latency during filtered playback

Both release trials met the 100 ms command and 250 ms visible-state targets during 4,096-tap stereo convolution. Each trial applied 24 queue edits in the ordinary desktop window. The reference is the Local control row in [SPEC section 17](../../../SPEC.md#17-proposed-qualification-targets).

| Measurement | Release A | Release B | Earlier debug owner |
|---|---:|---:|---:|
| Command acceptance p95 | 6.285 ms | 5.176 ms | 34.141 ms |
| Painted state p95 | 135.085 ms | 140.635 ms | 149.424 ms |
| Painted queue p95 | 163.569 ms | 168.080 ms | 179.845 ms |
| Captured stereo frames checked | 578,400 | 580,320 | 597,120 |
| Differing frames | 0 | 0 | 0 |
| New worker deadline misses | 0 | 0 | 189 |
| New ALSA underruns | 0 | 0 | 0 |

The comparisons used the same source, filter, worker quantum, output geometry and desktop measurement method. Both release executables came from clean commit `74fcccbc88bc4ab329c00e7ae59405d4c5d7c3d3`. The earlier trial used a debug owner with the same engine input digest and a retained release desktop. Scheduling and measurement windows varied. The worker counts a deadline miss when processing exceeds the audio time available. [Build identities and individual edit timings](performance.json) · [Worker counter](../../../../crates/earph-engine/src/worker/load.rs)

## Measurement

The 48 kHz input repeats a 257-frame tile with different values on each channel. The FIR applies gain 0.5 to the current sample and 0.25 to the sample 4,095 frames earlier. The engine declared 256 frames of graph delay. During each edit, the submitted frame count and private FIFO capture advanced. The verifier read both WAVs and independently applied their coefficients to every captured frame before Stop.

The observer started its monotonic timer immediately before invoking the public command and stopped the command timer after parsing its applied receipt. It read live AT-SPI properties and captured the Xvfb framebuffer. Each edit changed the owner revision and queue count. The state measurement used the owner/revision label. The queue measurement used the count and Add button together. Each pixel upper bound ends at the first capture matching the final crops. The raw samples also report the last observed old crop. The p95 uses the 23rd ordered observation from 24 edits.

The test ran on an Intel i7-8809G with Ubuntu 26.04.1 and CPUs 0–4 available to the fixture. Xvfb, the desktop, owner and private ALSA FIFO ran in isolated namespaces. The nominal output block held 64 frames. The FIFO reader requested up to 480 frames every 10 ms. The two captures each cover about 12 seconds. This record covers the Linux local control clause during correction. Physical presentation, two-hour endurance, macOS and other AC-32 performance gates have separate evidence.

## Replay

From a clean checkout of the recorded source, build both products together with Rust 1.98.1.

```sh
cargo build --release --locked --offline -p earph-engine --bin earph-engine -p earph-desktop --bin earph-desktop
```

From a checkout containing this evidence, pass the absolute product and X11 tools paths and a fresh output directory. The recorded build used a read-only dependency cache with temporary build storage. The source revision, owner input digest, lock digest and product hashes appear in [the record](performance.json).

```sh
taskset -c 0-4 docs/evidence/dsp/linux-active-fir-control-20261208/replay \
  "$DESKTOP" "$ENGINE" "$X11_TOOLS_ROOT" "$NEW_RUN_DIRECTORY"
```

The launcher stages the registered [Linux queue observer](../../desktop/linux-queue-visibility/observe.py) and its [private display](../../desktop/linux-queue-visibility/private-display). It checks their source hashes before adapting the current widget labels, framebuffer bounds and filtered playback fixture. The replay requires the original observer's Linux GUI tools, plus Ruby, Node.js and patch. The output directory retains the observer log, individual edit samples, owner diagnostics and verified summary. The replay removes generated WAVs, raw PCM and private display state on exit. To inspect those files, set `EARPH_KEEP_REPLAY_ARTIFACTS=1` before starting a fresh trial.
