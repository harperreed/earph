# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Project site: one static HTML file with inline CSS, no build step, published through GitHub Pages.
The Rust workspace is the product itself and does not change for the site.

## Users

Primary: Rust and audio developers who may read the code, run the offline harness, or contribute.
Secondary: audiophile listeners who will later play music through a USB DAC with Earph.
The site serves developers first and gives future listeners a short, honest preview.

## Product Purpose

Earph is an inspectable, local-first audio renderer and DSP engine in Rust.
It plays music to a chosen output, applies headphone or room correction, and shows every transformation.
Success means a listener can answer three questions: what is playing, what is happening to the samples, and what will reach the selected output.
Where an answer is unknown, Earph says so.

## Positioning

Earph treats truth about the signal path as the product.
Every claim it makes about playback is backed by recorded evidence: hashes, provenance, and qualification records.
It refuses to promise universal DAC support, audible benefits, or equivalence to HQPlayer or Dirac.

## Operating Context

Developers run `scripts/check` and the `earph-harness` CLI, which emits JSON and exits with status 2 on failure.
The harness generates deterministic PCM fixtures, renders through virtual output, and writes evidence records.
First hardware targets are Apple Silicon macOS and x86-64 Linux, through Core Audio and ALSA.
Planned sources are local files, a UPnP renderer, and Sendspin from Music Assistant.

## Capabilities and Constraints

Working now: schema checks, deterministic fixture generation, virtual-output rendering with fault injection, offline qualification, exact integer WAV/FLAC/AIFF decoding, an owner service with queue control and muted crash recovery, ALSA and Core Audio spikes, and DSP graph nodes.
Unfinished: integrated physical playback and network playback.
Safety: output starts muted; software volume onboarding proposes -40 dBFS attenuation, which is not a guarantee of safe acoustic level.
Name: "Earph" is the repository name; the spec says no final product name has been selected.

## Brand Commitments

Voice: plain, exact, and modest; state limits next to capabilities.
License: first-party code is MIT.

## Evidence on Hand

Repository: https://github.com/harperreed/earph (the primary call to action).
Spec: docs/SPEC.md. Real CLI commands and counts in README.md (72 fixtures, 1031 frames each, 288 clean renders, 18 fault cases).
No logo, screenshots, users, testimonials, benchmarks, or release downloads exist; do not invent them.

## Product Principles

1. Say what is known, and say what is unknown.
2. Evidence before claims.
3. Safety is an invariant, not a setting.
4. One semantic interface for people, apps, and agents.
