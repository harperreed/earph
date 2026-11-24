# Record license elections, rejected candidates, and protocol pins

Date: November 23, 2026.
Status: Engineering elections recorded. The legal review items below stay open.

## License elections

Two locked dependencies offer a copyleft license among their alternatives.
Earph elects a permissive alternative for each.
First-party code uses MIT; see [LICENSE](../../LICENSE).

| Dependency | Declared terms | Election |
|---|---|---|
| `r-efi` 5.3.0 and 6.0.0 | `MIT OR Apache-2.0 OR LGPL-2.1-or-later` | `MIT` |
| `self_cell` 1.3.0 | `Apache-2.0 OR GPL-2.0-only` | `Apache-2.0` |

Each election lives in the `selected_license` field of the reviewed provenance file under [dependency-licenses](../dependency-licenses).
The inventory copies that field into [dependency-lock.json](../dependency-lock.json).
`THIRD_PARTY_NOTICES.txt` now carries the Apache-2.0 text for `self_cell` and omits its GPL text.
The `r-efi` notice stays the published `AUTHORS` file, which contains the MIT permission text.

The inventory now refuses any dependency that offers a copyleft alternative without a recorded permissive election.
It also refuses an election that the declared expression does not offer.
This record states which offered terms Earph uses. It makes no other legal claim.

## Candidates outside the locked graph

The specification named three candidates that the implementation never adopted.
The inventory now records each as `not_adopted` and points here.

| Candidate | Implemented instead | Evidence |
|---|---|---|
| `rustfft` | An owned fixed radix-two FFT for the 512-point convolution kernel. | [convolution.rs](../../crates/earph-dsp/src/convolution.rs); the [DSP node plan](../superpowers/plans/2026-11-18-dsp-nodes.md) keeps the upstream dependency out of production manifests. |
| `camilladsp` | First-party PEQ, convolution, and routing nodes, plus a restricted importer for CamillaDSP filter text. | [DSP graphs](../dsp-graphs.md) and [correction text import](../correction-text-import.md). |
| `sendspin-rs` | The first-party `earph-sendspin` crate, pinned to one specification revision. | [lib.rs](../../crates/earph-sendspin/src/lib.rs); the [player plan](../superpowers/plans/2026-11-21-sendspin-player.md) uses the SDK for comparison, not as a dependency. |

`Cargo.lock` contains none of the three packages.
This record describes the implemented state. It does not rule out a later adoption.
A later adoption needs a new decision, a pinned revision, and a license review.

## Protocol pins

`dependency-lock.json` now holds a `protocols` list.
The generator reads each pin from the implementing source, so the lock goes stale when a source pin changes.

- Sendspin: the `SPEC_REVISION` constant in `earph-sendspin`.
- UPnP: every `urn:schemas-upnp-org:` identifier in the renderer sources.

The list covers network protocols only.
Local IPC, FFI, and stored-file schema versions stay in their own contracts.

## Bill of materials

`earph-harness sbom` writes [sbom.json](../sbom.json) in CycloneDX 1.6 JSON.
It lists every package of the dependency inventory with its `Cargo.lock` archive checksum and license terms.
An elected license appears as a concluded license; every other component carries its declared expression.
The document covers the audited workspace feature union and does not assert per-product linkage.
It holds no timestamp or serial number, so equal inputs give equal bytes.
`earph-harness sbom-check` fails when the file differs from the locked graph.

## Open items

These items need a legal review and stay open under REL-01.

- `dispatch` 0.2.0 declares MIT without its original copyright notice; see `upstream_notice_issue` in its provenance file.
- The Apple SDK binding crates keep the `requires_apple_sdk_distribution_review` status.
