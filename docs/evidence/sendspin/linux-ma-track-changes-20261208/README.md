# Linux Music Assistant track changes

Music Assistant issued 24 consecutive Next commands across 25 queue entries. Earph retained one session and the server retained the same connection. All 25 entries reached the expected title, artist, artwork and stereo tone. Stop returned the owner to idle and cleared its session, title and cover.

| Synthetic track | Artist | Captured tone |
| --- | --- | ---: |
| Moss Circuit | Grove Quartet | 303 Hz |
| Violet Arc | Wren Duo | 506 Hz |
| Cobalt Relay | Iris Trio | 777 Hz |

The first read of the fifth entry showed “Violet Arc” with the preceding track’s cover. The song clock read 108 ms. A subsequent read returned Violet Arc’s own cover. The last observation for that entry had the correct cover at 2,370 ms. The two reads bound the arrival time of the new cover.

## What ran

Music Assistant 2.10.12 and aiosendspin 10.2.1 served three generated FLAC files over an isolated bridge. A freshly paired Linux Earph owner played into an ALSA file output. The server loaded the 25 entries through its queue API. It issued each Next after the preceding entry passed the receiver checks. This run covers paced skips, owner state and digital output. Desktop rendering, real speakers and rapid skips require separate measurements.

At every destination, the server reported its queue index and track title. The fixture compared the live server connection with the original connection object. It counted client attachments and detachments through the last entry. Both counts stayed at zero. The record represents the single observed Earph session with ordinal 1.

The owner supplied the title, artist, clock, submitted frames, cover ID and detailed PNG. Every entry’s clock advanced by at least 1,099 ms. The ALSA file contains all 4,654,893 captured stereo frames at 48 kHz. Each entry has two consecutive quarter-second windows inside its observed frame interval. The lowest normalized tone score across these windows and channels was 0.99787.

The fixture reassembled the outgoing artwork fragments and hashed the decoded RGB pixels. Earph’s decoded cover matched those pixels at every destination. The server transformed the synthetic library pictures. For each transmitted picture, the verifier compares its pixel values with all three library originals.

The 25-entry run retained packet digests, decoded pixel digests and Earph’s PNG digests. A separate three-entry replay retained one wire PNG and one Earph PNG per track. Each archived wire fragment and receiver PNG matches the corresponding bytes hashed during the 25-entry run.

The running binary reported source commit `c6176490`. Its engine runtime input digest matched reference commit `9d4e6669`. The record includes both full revisions, the source digest and the exact server image digest.

## Verify offline

Run from the repository root with Ruby and FFmpeg available.

```sh
ruby docs/evidence/sendspin/linux-ma-track-changes-20261208/verify.rb
```

The verifier decodes the lossless capture and all nine PNGs. It checks the complete PCM digest, both stereo windows for every destination, the artwork fragments, the queue observations and the stopped state. The fixture generated all audio, artwork and track labels. [Queue observations and build provenance](track-changes.json)
