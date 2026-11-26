# Repeat the packaged owner startup checks

Use unsigned, verified development packages in disposable directories. Preserve the package manifest and all four executable hashes.

## Linux

Use the Ubuntu display image from the [previous packaged window check](../../packaging/ubuntu-built-runtime-20261126/attachment.json).
Run that check’s `attach-window` launcher with `observe-linux.py` mounted at `/operator/attach.py`.
Keep its original `observe.py` mount, private home, X server, D-Bus session and isolated process namespace.
The operator saves `startup.json` after each trial.

The first trial starts the package with an empty home. The second starts an owner first and sets `EARPH_RUNTIME`.
Both trials read the actual window and the packaged CLI before clicking Quit.

For the native package path check, create a second directory beside `bin` with basename bytes `7061636b616765642d80`.
Hard-link the three binaries from `bin` into that directory in the disposable candidate.
Use the same launcher with `observe-linux-path.py` mounted at `/operator/attach.py`.
The observer starts the window there, retires the first owner, and clicks Start local engine.
It checks the restored owner, then clicks Quit and checks the process count.

## macOS

Create a fresh private directory under `/private/tmp`. Keep the eventual runtime path under 60 UTF-8 bytes.
Place the verified candidate at `candidate-startup` and create a private `home2` directory.
Compile `HomeProbe.swift` with `xcrun swiftc HomeProbe.swift -o probe` in the trial directory.
Save the package facts in `product-proof.json` before running the operator.
The recorded facts are the source commit, manifest digest, per-product digests, file count and signing status.

Run `/usr/bin/python3 observe-macos.py` in that directory.
The probe must confirm the private Foundation home before the package starts.
The operator checks the engine's executable and its locked runtime file, then uses the packaged CLI to quit.
It terminates only its own GUI after checking the owner's exit. The result is in `observation.json`.

For the explicit runtime trial, run the same observer with `--explicit-runtime` in a fresh directory.
The native app and packaged CLI then receive the same `EARPH_RUNTIME`.
The observer checks that the default owner directory was never created.
