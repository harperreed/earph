# Mixed-rate Pause and Resume listening comparison

The shipping Mac player replayed about 41 ms after a settled Pause at 44.1 → 48 kHz. We measured the replay by matching the same musical passage before and after the silent interval. The continuous Apple converter preserved all 816,000 stereo frames of its own uninterrupted recording after removing 19,968 silent frames. Each path used the same synthetic stereo track and virtual Core Audio output. These runs used different pause durations.

The blind comparison contains 15 seconds of uninterrupted music from each path. It lets a listener judge the sound of the proposed converter independently of the pause fix. [Listen to A and B](https://artifacts.folk-fujita.ts.net/a/earph-progress/view#listening-comparison)

Doctor Biz heard no difference in the blind comparison. A used the continuous converter. B used the shipped AudioQueue player.

## Reproduce the excerpt

Run `node make-excerpt.mjs source.wav` from this directory. The file contains original plucked notes, bass and percussion. Timing pulses at 0.45 s and 16.45 s bracket the music.

Play the input at unity gain through both Mac paths. Capture each independently at 48 kHz, keeping both timing pulses. The shipped player used its standard AudioQueue system output. The standalone prototype supplied Float32 source samples to one Apple AudioConverter in the device callback. During Pause the callback emitted silence and held the converter position.

Assign the two uninterrupted recordings to A and B in random order. Create an empty output directory, then run `node prepare-pair.mjs recording-A.wav recording-B.wav output-directory`. The script uses Node.js, FFmpeg and FFprobe. It checks both timing pulses, levels and stereo channel correlations, then writes the recorded music in Float32 WAV format. Both published WAVs decoded to the exact trimmed stereo samples.

The technical record identifies the routes by hash and contains the measurements for all four captures. Open it after listening to preserve the blind comparison. [Comparison results](comparison.json)
