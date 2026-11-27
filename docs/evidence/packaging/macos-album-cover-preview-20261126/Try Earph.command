#!/bin/bash
# ABOUTME: Runs this copy of Earph with its own fresh home and player runtime.
# ABOUTME: Keeps the regular player, its saved queue and its settings separate.
set -euo pipefail
umask 077
folder=$(cd "$(dirname "$0")" && pwd -P)
player="$folder/Earph/Earph.app/Contents/MacOS/earph-desktop"
if [[ ! -x "$player" ]]; then
  echo 'Extract the whole ZIP, then open Try Earph.command from that folder.' >&2
  exit 1
fi
preview=$(mktemp -d /private/tmp/earph-preview.XXXXXXXX)
mkdir -m 700 "$preview/home"
export HOME="$preview/home" CFFIXED_USER_HOME="$preview/home" EARPH_RUNTIME="$preview/owner"
cd "$preview"
printf 'Earph preview folder: %s\n' "$preview"
exec "$player"
