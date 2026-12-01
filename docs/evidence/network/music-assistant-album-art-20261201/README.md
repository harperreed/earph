# An interrupted artwork clear can leave a Music Assistant player without a cover

Music Assistant 2.10.12 can display a track with an artwork URL while sending an empty artwork channel to Earph. We reproduced one cause with aiosendspin 10.2.1. The affected listening session did not retain its artwork messages, so its cause remains unknown.

In a real two-track run, an ordinary skip preserved the cover. Both tracks had the same album, artist and generated artwork. Earph’s owner kept cover ID 1. The native controller read identical pixels before and after the skip. This run used the [isolated Music Assistant fixture](../sendspin-display-20261129/README.md) with a private software output.

## Interrupted update

The isolated regression uses the pinned server’s task scheduler, provider and artwork encoder. It supplies generated tracks and records outgoing image sizes. It schedules a second track update immediately after the encoder sends a clear. The second track uses the same artwork URL.

| Provider | Track update | Announced image sizes in bytes | Current image on request |
| --- | --- | --- | --- |
| Stock | Ordinary | 273, 0, 273 | 273 bytes |
| Stock | During clear | 273, 0 | Empty |
| Candidate | Ordinary | 273, 0, 273 | 273 bytes |
| Candidate | During clear | 273, 0, 273 | 273 bytes |

The stock provider clears the group’s image before it forgets the last URL. If the next update cancels the clear between those operations, it skips sending the same URL. The [candidate patch](reset-artwork-before-clear.patch) moves the two URL resets before the first awaited artwork clear. The regression exercises this change in memory. It makes no changes to an installed server.

In the stock failure case, switching to a track with different cover art and then returning to the original track made the server send both images.

Run from this directory with the pinned image cached locally.

```sh
docker run --rm -i --pull=never --read-only --network none \
  --entrypoint /app/venv/bin/python \
  ghcr.io/music-assistant/server@sha256:f6bedec4f610735f504ff209201fc7340542a7283b6a4043dfaa72f14dd93a97 \
  -B - < verify.py
```

Sendspin uses an empty image announcement to clear the artwork channel. Earph must honor it even if the album title stays the same. [Sendspin artwork role](https://github.com/Sendspin/spec/blob/main/roles/artwork/v1.md)
