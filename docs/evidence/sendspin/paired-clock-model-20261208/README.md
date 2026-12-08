# Two receivers on one Sendspin timeline

With drift correction enabled, the two modeled outputs stayed within 1.628 ms of each other with exact queue reports. When the receivers reported their positions in steps of 64 frames, their peak separation reached 5.282 ms. Without correction, the opposing clocks moved about 600 ms apart over ten minutes.

| Clock offset | Report step | Correction | Peak separation | 95th percentile | Final separation |
| --- | ---: | --- | ---: | ---: | ---: |
| −500 and +500 ppm | Exact | On | 1.628 ms | 1.549 ms | 1.396 ms |
| −500 and +500 ppm | Exact | Off | 600.063 ms | 570.062 ms | 600.063 ms |
| −500 and +500 ppm | 64 frames | On | 5.282 ms | 5.036 ms | 4.728 ms |
| −500 and +500 ppm | 64 frames | Off | 600.728 ms | 570.729 ms | 600.728 ms |
| Both 0 ppm | Both report models | On and off | 0 ms | 0 ms | 0 ms |

Each receiver ran the production scheduling algorithm against 24,000 shared chunk timestamps. The output clocks had independent rates and wake times. The verifier reconstructed each output time from its clock rate and the number of frames it accepted. Every chunk retained at least 1,199 of 1,200 source frames. See the [experiment inputs](protocol.md) and [per-receiver results](clock-test.json).

The 64-frame reports gave the two receivers different estimates of their initial queue depths. With opposite clock offsets, the first chunk ends were already 0.753 ms apart. At peak separation the slow output was 1.945 ms late and the fast output was 3.337 ms early.

The model assumes an exact mapping to server time and audio available before each write. AC-17 still requires simultaneous digital and acoustic measurements on independent devices, including recovery and a latency change.

## Replay on Linux

Build the library at the recorded source revision with Rust 1.98.1. Pass its absolute path and a fresh output directory to the replay. The replay checks the scheduler, output model, fixture and protocol against their recorded hashes. It compares all eight summaries and the full trace with the original run.

```sh
cargo build --locked -p earph-sendspin
docs/evidence/sendspin/paired-clock-model-20261208/replay \
    "$PWD/target/debug/libearph_sendspin.rlib" "$PWD/target/paired-clock-run"
```

The replay uses Bash, Git, Rust, awk, jq, gzip, the GNU core utilities and Ruby.
