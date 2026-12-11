# Linux listening modes preserve the same FIR samples

Quality Focused, Balanced and Low Latency rendered the same 1,283 stereo frames through a local Linux playback owner. Every sample, including the FIR tail, matched direct convolution. The older local mode-switch test only captured the last mode. [Recorded trials](performance.json) · [Earlier mode-switch test](../ac32-linux-20261126/listening-mode-switch.json)

| Saved mode | Graph ceiling (frames) | Graph delay (frames) | Selected ALSA buffer (frames) |
|---|---:|---:|---:|
| Quality Focused | 1,024 | 256 | 4,096 |
| Balanced | 512 | 256 | 4,096 |
| Low Latency | 256 | 256 | 4,096 |
| Low Latency | 256 | 256 | 256 |

Low Latency kept the explicitly selected ALSA buffer. A fresh owner rendered identical audio with the smaller buffer selected before playback. The owner compiled the graph at the 64-frame output period in every run. ALSA checked the installed period and buffer against the exact request. These values describe client-side buffer capacity. Physical delay and sustained performance need separate measurements. [Graph quantum](../../../../crates/earph-engine/src/graph.rs) · [ALSA parameter check](../../../../crates/earph-alsa/src/native.rs)

## Capture

Each trial started a fresh owner with a private runtime and an ALSA configuration containing a file PCM and a null slave. The controller sent JSON envelopes through the Engine CLI. The FIR importer used that same private runtime.

```sh
ALSA_CONFIG_PATH="$CONFIG" earph-engine owner --runtime "$RUNTIME"
earph-engine request --runtime "$RUNTIME" < command.json
earph-engine import-fir --runtime "$RUNTIME" fir.wav
```

The controller selected software volume and consented while muted. It queued a generated 1,025-frame stereo S24 WAV at 48 kHz and started a local-file session. It imported a three-tap Float64 WAV and saved an input → stereo convolution → output graph. All profiles declared 256 MiB for each memory limit. Each preview reported 256 frames of graph latency.

The controller applied the saved profile using the preview token and graph hash. It checked the active graph, muted state, and cleared output consent. After granting fresh consent, it unmuted, waited for idle, and shut down the owner. Each capture includes the full graph delay and two trailing FIR frames. The output retained the owner’s −40 dB software gain.

The debug binary reported a dirty source tree at commit `ad55b7c67d1be52a026527b74a4812e68861340f`. A separate private owner returned its embedded build record through `diagnostics.preview`. Its executable SHA-256 matched the binary used for all four captures. The record includes compiler, target, Cargo.lock and source-input digests. [Build and fixture record](performance.json)

## Check the archived samples

Run this command from the repository root. Supply a fresh directory on private disk. The command verifies all four original captures with Ruby’s standard libraries and creates the directory with mode 0700.

```sh
ruby docs/evidence/dsp/linux-listening-mode-samples-20261211/verify.rb ./listening-mode-check
```

The verifier reads the source samples and both channels’ coefficients from the archived WAVs. It applies the 256-frame delay, direct convolution, −40 dB gain, and signed 24-bit quantization. It compares every captured byte with that result. The directory retains the reference PCM, four independently captured PCM files, and both WAVs. [Archived fixtures and captures](captures.tar.gz) · [Verifier](verify.rb)
