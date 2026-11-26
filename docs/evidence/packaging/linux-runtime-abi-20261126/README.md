# Offline startup of the Linux development package

Use the four unchanged executable files identified in the companion receipt. The candidate directory must contain `bin/` and `package.json`. Run these checks on an x86_64 Linux system with the pinned image already cached. The runner maps the package read-only and runs as your numeric user.

For a base image, pass its digest and the candidate directory directly to `run-root`. For a supplemental root, obtain each public Ubuntu archive file listed in its JSON manifest. Append each package's `path` to the manifest's `archive` URL. Save the files in a private directory. The root builder verifies their SHA-256 hashes before extraction.

```sh
./build-root ubuntu26-desktop.json "$deb_directory" "$new_private_output"
./run-root "$(cat "$new_private_output/image-id")" "$candidate"
```

The container prints its OS and libc version, resolved library paths and hashes, product entry observations and exit codes. When the root provides Xvfb, the runner verifies the title, owner PID and mapped state of the application window. The framebuffer uses a local socket. The runner closes the disposable desktop after observing the window.

To inspect the packaged ELF files independently, run the following commands for each executable. The version indexes in the dynamic symbol table refer to provider libraries in the version needs table.

```sh
readelf --wide --program-headers "$product"
readelf --wide --dynamic "$product"
readelf --wide --dyn-syms "$product"
readelf --wide --version-info "$product"
```

The ELF table lists every named undefined dynamic symbol. Empty provider and version columns identify unversioned imports. The receipt distinguishes loader resolution, entry into application code and a viewable window. Loader addresses and window IDs can vary between runs.
