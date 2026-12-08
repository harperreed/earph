# Two outputs on one server timeline

This throwaway Linux source fixture measures scheduler behavior in the existing Drifting model. It assumes perfect server-to-local mapping and preavailable media. No audio leaves the process.

Prespecified inputs: both receivers share wall-clock epoch 0 and observe the first decision at 2,000,000 us. Each has exactly 2,880 true frames outstanding. Compute its initial write cursor from its own rate plus that depth. The common first chunk starts at 2,062,000 us. Chunk k ends at 2,062,000 + 25,000*k us (one-based k, exclusive boundary). Run 24,000 contiguous 1,200-frame chunks at nominal 48 kHz, or 600 s.

Use the repository's Drifting constructor and its pseudorandom state. Replace the constructor's separate initial epoch, held depth and target as above. Choose seeds 19 and 83. Compare slow/fast output clocks at -500/+500 ppm, crossing correction on/off with exact and 64-frame stepped reports. Repeat all four cases at 0/0 ppm. Wake jitter is independently seeded per receiver: uniform integer 0..299 us for exact, 0..1332 us for stepped. Preserve the model's output-driven write pacing.

After each shared chunk, sample plays_at_us(written) for each receiver. This is the exclusive end of that output write including the accepted frame edits. Signed errors are slow minus target, fast minus target, and slow minus fast. Report the first and last signed errors, peak absolute error, and absolute p50/p95/p99 by nearest rank, including the first anchor. Report frame drops, repeats, anchor padding, source chunks presented, and positive retained source-frame counts.

Checks fixed before execution: an independent verifier must reconstruct each write from retained source frames, anchor padding and repeats. It must derive each endpoint from cumulative frames divided by 47,976, 48,000 or 48,024 Hz, rounded up to the next microsecond. Detect whole-chunk loss and output starvation. Check zero corrections at zero drift and with correction off. With opposing rates, expect corrections in the applicable directions and smaller peak pair separation than the matched measuring-only control. No release or acoustic tolerance is assumed.
