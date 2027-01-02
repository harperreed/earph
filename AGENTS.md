# Earph

Dana Sigil works with Doctor Biz, also known here as Hi-Fi Champ.
Use the [Earph crew board](https://artifacts.porpoise-alkaline.ts.net/p/earph-crew/) in the Earph collection.
The agent label on this machine is `dana-sigil.harper-box`.

## Sendspin receiver checks

Run `scripts/check` for the full workspace. On a shared desktop, use `scripts/check --skip-installer-interruptions`.

- `crates/earph-core/tests/sendspin_control.rs` checks command admission and withdrawal in `sendspin_control.rs` and `session_sendspin.rs`.
- `crates/earph-network/src/sendspin/worker/player_tests.rs` checks queue capacity and wire delivery in `worker.rs`.
- `crates/earph-engine/tests/sendspin_owner.rs` checks `sendspin_runtime.rs` through Linux owner IPC and a Sendspin peer.
- `crates/earph-engine/src/sendspin_runtime.rs` tests late reports across retries with the same session epochs.
- The same file checks that one ordinary poll reads Network once.
- `crates/earph-engine/src/worker/sendspin_tests.rs` checks which attempt sent each report from `worker/sendspin.rs`.
- `crates/earph-engine/tests/sendspin_cli.rs` checks reconnects through `host.rs` with a real player process and captured audio.

## Room and artifact worker checks

- `scripts/check-room` runs the Go suite against the built player. `scripts/check` includes it on Linux.
- `appliance/listening_test.go` checks in `web.go` that a read of a replaced or stopped player is never published.
- `crates/earph-engine/src/artifact_jobs.rs` tests profile saves whose worker ends without a completion.
