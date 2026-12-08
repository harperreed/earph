# Install Earph Room

Use the **arm64** package on 64-bit Raspberry Pi OS Trixie or Debian 13 for ARM. Use the **amd64** package on a 64-bit Intel or AMD PC running Debian 13. Both packages start the receiver with systemd. Connect your speakers or USB DAC. Put the receiver and Music Assistant on the same network.

1. Copy the package to your receiver. In its download directory, type `sudo apt install ./earph-room_` and press Tab to complete the filename. If the shell lists several files, choose the download for your architecture. Press Return to install it.
2. Print the private setup link.

   ```sh
   sudo -u earph-room earph-room access
   ```

3. Open the private HTTPS link on your phone. The receiver creates its own certificate. Compare its SHA-256 fingerprint with the terminal before trusting it. Treat the link like a password. If your phone cannot resolve the receiver's `.local` name, replace the hostname in the link with its LAN IP.
4. In **Room setup**, enter the Music Assistant IP and choose an audio output. Select **Join Music Assistant**. If the server requests first-time pairing, complete the displayed instructions.
5. Choose the receiver in Music Assistant and start a track. Use the room's web page to adjust DSP.

Earph starts at boot under the dedicated `earph-room` account. It stores settings and the encrypted GNOME keyring in `/var/lib/earph-room`. A private D-Bus session gives the service access to that keyring without a desktop login. The encrypted boot credential in `/var/lib/earph-room-keys` depends on the machine's systemd host key. Keep those together when backing up the receiver. Removing the package preserves them.

## Check the receiver

```sh
systemctl status earph-room.service earph-room-keyring.service
journalctl -u earph-room.service -u earph-room-keyring.service -b
aplay -l
```

If no DAC appears in `aplay -l`, check its connection and power. The web page uses TCP port 8741. If the receiver has a firewall, allow that port from your LAN.

## Build a package

On a Debian 13 build machine of the target architecture, use the Rust and Go versions in the repository manifests. Install `uv` and the native build tools.

```sh
sudo apt install build-essential cmake pkg-config libasound2-dev binutils dpkg-dev
scripts/package-linux-appliance --output "$PWD/earph-room_0.1.0-1_$(dpkg --print-architecture).deb"
```

For a cross build, compile the locked `earph-engine` and `earph-credentials` release binaries against the target Debian system first. Pass their directory to `scripts/package-linux-appliance --arch arm64 --native-dir DIRECTORY --output FILE.deb`. The packager cross-builds the Go receiver, checks every executable's architecture and includes the dependency notices and covered source archives.
