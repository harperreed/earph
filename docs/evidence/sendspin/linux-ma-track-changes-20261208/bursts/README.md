# Rapid receiver Next commands on Linux

Earph admitted and sent all ten Next commands in four bursts. Music Assistant advanced its queue one entry per command. Every command kept the original receiver session and server connection. Both connection counters stayed at zero. Stop returned Earph to idle and cleared the session, title and artwork.

| Burst | Next commands | Queue indices reached | Settled track | Player transition |
| --- | ---: | --- | --- | --- |
| 1 | 2 | 1, 2 | Cobalt Relay | Clear |
| 2 | 2 | 3, 4 | Violet Arc | Start |
| 3 | 4 | 5, 6, 7, 8 | Cobalt Relay | Clear |
| 4 | 2 | 9, 10 | Violet Arc | Start |

The harness submitted the public owner control `sources.sendspin.command` with `command=next`. The desktop uses this operation. This run exercised the receiver API directly. Each applied owner receipt recorded admission. A separate server measurement recorded when Music Assistant entered and returned from its queue’s Next method, including the before and after indices. Sendspin defines no wire acknowledgement for this command.

Within bursts, consecutive requests started 165.7–206.4 ms apart. The owner still showed the prior settled title at every request. The server sent destination metadata 2.060–2.375 seconds after each burst’s last receipt. These intervals measure this isolated run. Every burst settled before the next one began.

The library files used 44.1, 48 and 96 kHz. Music Assistant sent 48 kHz, 16-bit stereo PCM throughout. The complete ALSA capture contains 1,055,013 frames. Source rates and the formats declared on the wire appear separately in the record.

The initial track and four destinations each had matching titles, artists, decoded cover pixels and advancing clocks. On the first and third bursts, the first read of the new title still had the previous cover. A later read returned the correct cover in both cases. The complete recording yielded the sustained sequence 303, 777, 506, 777 and 506 Hz. This measurement requires two consecutive 250 ms windows. Shorter transients and acoustic playback remain unmeasured.

## Setup attempts

| Attempt | What the fixture recorded |
| --- | --- |
| 1 | Pairing completed. Before the first Next, setting gain returned `INTERNAL_FAULT` with “local operational storage failed.” The receipt omitted the failing operation and OS error. |
| 2 | The private Secret Service had a default session collection. Credential initialization exited unsuccessfully before pairing. The fixture retained neither the store error class nor the process error text. |
| 3 | All ten commands and five track observations completed. A duplicate timestamp argument in the harness logger interrupted the run before the explicit stop check. |
| 4 | All receiver, queue, clock, artwork, PCM, connection and stop checks passed. |

The first two runs used a host temporary directory for the private owner runtime. The next two used a 32 MiB container tmpfs. An available-space probe on each later run reported 33,538,048 bytes before setting gain. Neither failed attempt captured contemporaneous quota or filesystem error details. The setup failure causes remain unresolved.

## Verify offline

Run from the repository root with Ruby and FFmpeg available.

```sh
ruby docs/evidence/sendspin/linux-ma-track-changes-20261208/bursts/verify.rb
```

The verifier compares the entire decoded PCM digest, then checks both channels of five disjoint, chronological capture intervals. It independently scans all complete quarter-second windows for sustained tone order. It also checks the original burst PNG digests and RGB pixels against the identical files in the parent artwork directory. [Recorded controls and measurements](bursts.json)
