# Music Assistant process restart on Linux

Earph kept its Sendspin session when Music Assistant stopped during playback. The replacement server recognized the paired player. Its active queue was empty. A new play request from Music Assistant produced the next track on the same Earph session.

| Observation | Music Assistant | Earph |
| --- | --- | --- |
| Before shutdown | PID 7 played “Moss Circuit” at index 0 of 2. | Reported Grove Quartet, cover 1 and 2,291 ms. Both channels carried 303 Hz. |
| While offline | PID 7 completed server shutdown and exited. | Kept the owner, session, stream epoch and mute setting. Reported buffering, cleared the title, artist, cover and position, and retried the connection. |
| After startup | PID 1 accepted the paired player. The active queue was idle with zero items. | Still reported reconnecting before the server requested playback. |
| After the play request | The server called `play_media` for “Violet Arc”. It played at index 0 of 1. | Reported one reconnect, Wren Duo, cover 2 and 2,354 ms. Both channels carried 506 Hz. |
| After Earph Stop | | Returned to idle and cleared the session, title, artist, cover and position. |

The fixture ran Music Assistant 2.10.12 with aiosendspin 10.2.1. It paired once against an explicit address on an internal Linux bridge. The first process loaded the two providers explicitly in safe mode. Its replacement started normally with the same settings and storage. Both used generated local media. Earph ran throughout with a private Secret Service and an ALSA file output. The fixture issued one receiver start and one final stop.

The captures contain all 126,781 stereo frames exported before shutdown and all 131,800 exported during replacement playback. The verifier decodes both FLAC files and compares each complete PCM hash. It measures two consecutive quarter-second windows in both channels per capture. The 67 receiver samples use elapsed milliseconds and ordinal identities. The build reported a dirty checkout at `ad55b7c6`. Its engine input digest matched all 371 independently hashed inputs in that Git commit and in the checkout. [Run record and product hashes](restart.json)

This single graceful restart covers an explicit new play request. Automatic restoration of the interrupted song or queue did not occur. The fixture used one server address and digital capture. It recorded artwork IDs and did not compare artwork pixels or measure sound from speakers.

## Verify offline

From the repository root, run the following command with Ruby and FFmpeg installed.

```sh
ruby docs/evidence/sendspin/ma-process-restart-linux-20261211/verify.rb
```
