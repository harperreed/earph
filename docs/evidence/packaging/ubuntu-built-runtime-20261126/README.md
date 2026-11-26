# Ubuntu reference build

Use this fixture to repeat the x86_64 Linux package build on the Ubuntu version used by CI.
The [build receipt](build.json) identifies the source commit, compiler, image and executable digests.
The [package list](build-packages.tsv) records the actual packages installed by APT during qualification.

Build the supplied Dockerfile for linux/amd64. It pins the Ubuntu base digest.
APT selects packages from the configured Ubuntu repositories, so compare the resulting versions with the package list.

Run [build-products](build-products) inside that image with the source commit as its only argument.
Use a clean copy of that commit at `/src`, including Git metadata and the tracked test fixtures.
Mount the pinned Rust toolchain at `/rust` and an offline Cargo registry at `/cargo`.
Populate the registry from the locked crate archives. Cargo checks their digests during the offline build.

Use fresh writable directories for `/output`, `/products` and `/src/target`.
The owner test creates private runtime data. Provide a writable private `/tmp`.
The recorded run used the invoking UID, a read-only container root, no network and no device mounts.

Use the resulting harness and four executables with the [package procedure](../../../native-packaging.md).
Compare the packaged executable digests with `/products/product-hashes`.
The two Cargo JSON streams record which products and dependencies the compiler actually built.
