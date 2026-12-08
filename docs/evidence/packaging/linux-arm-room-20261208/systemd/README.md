# ARM64 receiver installation and reboot

A Debian 13 ARM64 guest started the downloaded receiver under the dedicated `earph-room` account. The package enabled the service at installation. A signed-in client kept its session after a service restart. A second client signed in before the guest reboot and kept its session afterward. The pairing identity read from Secret Service matched across each restart.

The APT input was the same `earph-room` 0.1.0-1 archive used in the [ARM playback check](../README.md). The guest had a read-only, local APT source populated from Debian’s signed package index. It had no network adapter. QEMU booted the Debian cloud image’s kernel and initramfs on an emulated Cortex-A72.

## What the checks read

The [package installation test](../../../../../appliance/debian/test-install) read the room over HTTPS, initialized a disposable Sendspin identity, restarted the systemd service and compared successive reads of that identity. It requires a disposable VM.

The [boot check](check-boot) saved the initial boot ID, TLS certificate hash, encrypted boot credential hash and client cookie inside the guest. On the next boot, it checked the changed boot ID, matching hashes, prior session, service UID and Sendspin identity. Anonymous room-state reads returned 401 on both boots. Signed-in reads returned 200.

The run measured the named Linux package and its real systemd, D-Bus and Secret Service dependencies. Reboot here means reboot of the virtual machine. The separate playback check covers the virtual audio device.

APT installed the published archive and the locally built candidate in separate fresh guests. Both had Debian version `0.1.0-1`. The published archive starts with SHA-256 `1eaaa61d`. The local candidate starts with `ad440125`. Two additional checks used an already provisioned guest. The record identifies each base image and retains the serial transcript digest for each run. [Boot checks](boot-checks.json)

The published `check-boot` operator accepts `--disposable-vm install` on a fresh fixture, then `--disposable-vm reboot` on its next boot. The read-only fixture medium at `/mnt/room` provides the named release archive, its Debian dependencies as a local APT repository, and the repository’s `appliance/debian/test-install` as `test-install`. The second clean guest substituted the recorded local candidate digest and installed its local package file.
