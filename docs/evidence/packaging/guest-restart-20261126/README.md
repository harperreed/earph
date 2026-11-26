# Restart a guest during package activation

This fixture resets a disposable x86-64 KVM guest while an upgrade has three incoming binaries in place.
Guest recovery compares the complete prior prefix, including the operator's files.

Use the private guest assets from the [installer interruption run](../installer-interruptions-kvm-linux-20261126.json).
Prepare a schema-2 Linux package request with its notice, inventory and cached archive inputs.
Use a matching development harness and its package_install test executable.
The fixture builds and verifies two unsigned packages.
Their four minimal ELF payloads exercise the package validator and never execute.

From the repository root, set these paths to the retained local inputs.
Choose a fresh output directory for STAGE. The launcher currently pins guest work to logical CPU 7.

```sh
fixture=docs/evidence/packaging/guest-restart-20261126
"$fixture/prepare.sh" "$GUEST_ASSETS" "$STAGE" "$PACKAGE_REQUEST" "$HARNESS" "$PACKAGE_INSTALL_TEST"
uv run --offline --no-project --python /usr/bin/python3 "$fixture/restart.py" "$STAGE" first-run
```

The launcher creates the raw disk exclusively and checks the private QEMU monitor.
Guest init matches the virtual disk serial, sector count and one-use marker before formatting it.
The operator saves a pre-upgrade reference on ext4, then waits at the counted activation step.
The launcher requests one virtual reset after the serial witness confirms the journal phase and live bytes.
The next boot validates the journal, recovers, compares, and powers down.
The private trial directory retains both the serial log and QMP exchange.

Read [the receipt](verification.json) for the measured inputs and limits. [Serial transcript](serial.txt) · [QMP exchange](qmp.json)
