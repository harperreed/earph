#!/usr/bin/env bash
# ABOUTME: Assemble a fresh initramfs from the pinned kernel, guest userland and synthetic packages.
# ABOUTME: Run on x86-64 Linux before invoking restart.py with the resulting stage.
set -euo pipefail
if [[ $# != 5 ]]; then
  echo 'usage: prepare.sh PREVIOUS_GUEST_ASSETS NEW_STAGE PACKAGE_REQUEST HARNESS PACKAGE_INSTALL_TEST' >&2
  exit 2
fi
here=$(cd "$(dirname "$0")" && pwd)
guest=$(realpath "$1")
stage=$(realpath -m "$2")
harness=$(realpath "$4")
test_bin=$(realpath "$5")
mkdir -m 0700 "$stage"
image=$stage/image
mkdir -p "$image"/{bin,dev,disk,etc,lib64,packages,proc,run,sys,tmp,usr/lib/x86_64-linux-gnu}
uv run --offline --no-project --python /usr/bin/python3 "$here/make-packages.py" "$3" "$stage/inputs" "$harness"
cp "$guest/vmlinuz" "$stage/vmlinuz"
cp "$guest/image/bin/busybox" "$image/bin/"
ln -s busybox "$image/bin/sh"
cp "$guest/image/etc/"{passwd,group} "$image/etc/"
cp -L "$guest/image/lib64/ld-linux-x86-64.so.2" "$image/lib64/"
install -m 0755 "$harness" "$image/bin/earph-harness"
install -m 0755 "$test_bin" "$image/bin/package_install"
install -m 0755 /usr/sbin/mkfs.ext4 "$image/bin/"
# Resolve runtime libraries only for these known local system tools and trusted Rust builds.
while IFS= read -r library; do
  cp -L "$library" "$image/usr/lib/x86_64-linux-gnu/"
done < <(ldd "$harness" "$test_bin" /usr/sbin/mkfs.ext4 | awk '$2 == "=>" && $3 ~ /^\// {print $3}' | sort -u)
install -m 0755 "$here/guest-init" "$image/init"
install -m 0755 "$here/operator" "$image/operator"
for version in v1 v2; do
  cp -a "$stage/inputs/$version/candidate" "$image/packages/$version"
done
v1_count=$(jq '.files | length' "$image/packages/v1/package.json")
v2_count=$(jq '.files | length' "$image/packages/v2/package.json")
test "$v1_count" = "$v2_count"
echo "$v2_count" > "$image/file-count"
(cd "$image" && find . -print0 | LC_ALL=C sort -z | cpio --null -o -H newc --owner=0:0 --quiet) | gzip -1n > "$stage/initramfs.cpio.gz"
sha256sum "$stage/vmlinuz" "$stage/initramfs.cpio.gz" "$image/packages/"{v1,v2}/package.json
