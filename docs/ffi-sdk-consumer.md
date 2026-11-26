# Earph control SDK

This archive contains the versioned native control library, Swift and Kotlin bindings generated from it, and two command-line examples. The target and version appear in `sdk.json`. Use the archive matching the consumer process architecture.

Compare the archive's SHA-256 digest with the release receipt before unpacking. From the unpacked directory, run `shasum -a 256 -c SHA256SUMS` on macOS or `sha256sum --check SHA256SUMS` on Linux.

## Use the control client

Start an Earph owner and pass its private runtime directory to the client. Both bindings expose `bindingVersion()`, `LocalClient`, and `RequestCancellation`. A request takes a UTF-8 JSON command encoded as bytes and returns the owner's reply bytes. Drop the Swift reference or call Kotlin `close()` to release the handle. Handle release leaves the owner running.

The Swift and Kotlin examples in `examples/` send control frames, release the first handle, reconnect and check cancellation. They run without access to an Earph checkout.

## Compile and run the examples

Supply Node, the matching Earph engine executable and at least one language toolchain. For Swift, supply `swiftc`. On macOS, select the installed SDK with `SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"` for the child process if needed. For Kotlin, select a JVM compiler, Java, unzip and the separate JNA 5.19.1 JAR. The helper verifies that JAR against its pinned digest before extracting its native dispatcher. Commands below take absolute paths.

```sh
node tools/check-consumers.mjs --engine "$ENGINE" --output "$NEW_DIRECTORY" \
  --swiftc "$SWIFTC" --kotlinc "$KOTLINC" --jna "$JNA_JAR"
```

Omit the Kotlin arguments for a Swift-only check. Omit the Swift argument for a Kotlin-only check. The check compiles inside the new directory. It starts a private owner, compares two state replies per language with the CLI, and shuts that owner down. Read `summary.json` in the output directory for the tested version and native library hash.

For your Swift program, compile `swift/earph_ffi.swift` alongside your own sources. Pass `-I swift -L lib -learph_ffi -Xcc -fmodule-map-file=swift/earph_ffiFFI.modulemap` and make the archive's `lib/` directory available to the native loader. For Kotlin, compile `kotlin/uniffi/earph_ffi/earph_ffi.kt` with your sources and JNA on the classpath. Set the JVM property `uniffi.component.earph_ffi.libraryOverride` to the absolute path of the archive's native library.

## Source and notices

Read `notices/LICENSE` and `notices/THIRD_PARTY_NOTICES.txt` for license terms. The original MPL-covered source archives and their checksums are in `notices/mpl-sources/`. They cover the audited workspace dependency set. JNA and the language compilers are supplied by the consumer.
