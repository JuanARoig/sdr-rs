#!/bin/bash
# Pass the destination .icns path when building the macOS bundle.
set -euo pipefail
src="$(dirname "$0")/receiver.png"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
icons="$tmp/Receiver.iconset"
mkdir "$icons"
for n in 16 32 128 256 512; do
    stem="$icons/icon_$n"x"$n"
    sips -z "$n" "$n" "$src" --out "$stem.png" >/dev/null
    sips -z "$((2*n))" "$((2*n))" "$src" --out "$stem@2x.png" >/dev/null
done
iconutil --convert icns --output "$1" "$icons"
