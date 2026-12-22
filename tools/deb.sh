#!/usr/bin/env bash
# Run after the native release build on Debian or Ubuntu.
set -euo pipefail
cd "$(dirname "$0")/.."
base=$PWD
binary="$base/target/release/sdr-rs"
version=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
case "$arch" in amd64|arm64) ;; *) exit 1 ;; esac
test -n "$version"
test -x "$binary"
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
mkdir -p debian pkg/DEBIAN
install -Dm755 "$binary" pkg/usr/bin/sdr-rs
install -Dm644 "$base/assets/receiver-256.png" pkg/usr/share/icons/hicolor/256x256/apps/sdr-rs.png
install -Dm644 "$base/LICENSE" pkg/usr/share/doc/sdr-rs/copyright
install -Dm644 "$base/README.md" pkg/usr/share/doc/sdr-rs/README.md
mkdir -p pkg/usr/share/applications
cat > pkg/usr/share/applications/sdr-rs.desktop <<'EOF'
[Desktop Entry]
Type=Application
Name=sdr-rs
Comment=Receive and record radio signals
Exec=sdr-rs
Icon=sdr-rs
Terminal=false
Categories=AudioVideo;HamRadio;
EOF
echo 'Source: sdr-rs' > debian/control
deps=$(dpkg-shlibdeps -O pkg/usr/bin/sdr-rs | sed -n 's/^shlibs:Depends=//p')
test -n "$deps"
cat > pkg/DEBIAN/control <<EOF
Package: sdr-rs
Version: $version
Architecture: $arch
Maintainer: Juan Roig <JuanARoig@users.noreply.github.com>
Section: hamradio
Priority: optional
Depends: $deps, libgl1, libxkbcommon0, libx11-6
Suggests: libsoapysdr0.8, soapysdr-module-all
Homepage: https://juanaroig.github.io/sdr-rs/
Description: Software-defined radio receiver
 Tune, demodulate and record signals from USB and network receivers.
EOF
out="$base/target/sdr-rs_${version}_${arch}.deb"
dpkg-deb --root-owner-group --build pkg "$out"
test "$(dpkg-deb -f "$out" Architecture)" = "$arch"
dpkg-deb -x "$out" verify
cmp "$binary" verify/usr/bin/sdr-rs
verify/usr/bin/sdr-rs --version | grep -F "$version"
verify/usr/bin/sdr-rs --seconds 0.25 --audio-out check.wav
test -s check.wav
