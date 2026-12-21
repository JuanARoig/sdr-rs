#!/usr/bin/env bash
# Pinned SDK checkout cache. The Android build can run offline after this step.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
sdk=${SDR_RS_USB_SOURCES:-"$here/../target/usb-sources"}
mkdir -p "$sdk"
cd "$sdk"
fetch_driver() {
  local dir=$1 repo=$2 revision=$3
  if [[ ! -d $dir/.git ]]; then
    git init -q "$dir"
    git -C "$dir" fetch -q --depth 1 "https://github.com/$repo.git" "$revision"
    git -C "$dir" checkout -q --detach FETCH_HEAD
  fi
  [[ $(git -C "$dir" rev-parse HEAD) = "$revision" ]] && git -C "$dir" diff --quiet HEAD -- || {
    echo "Expected clean $repo at $revision" >&2
    exit 1
  }
}
fetch_driver usb libusb/libusb 2301d0954f39090b69e3322f8f061a4100fae0da
fetch_driver air airspy/airspyone_host fc61ab6be57ed61f0e2bdd9c6dfae74cacef57d0
fetch_driver hf airspy/airspyhf eebf116c4a1dc52a6978a3a1f7968a5fa7f065f9
fetch_driver hydra hydrasdr/hydrasdr-host a62d24fcbcc4c7c40dd437de5cdc861cef1bed16
fetch_driver hack greatscottgadgets/hackrf 6166455ade2685559d2472e8ec8e178f5279bd14
if [[ ${1:-} == --fetch ]]; then exit 0; fi
cc=$1
out=$2
mkdir -p "$out"
printf '%s\n' '#define LIBUSB_DESCRIBE "2301d095"' > "$out/version_describe.h"
build_usb_lib() {
  local lib=$1
  shift
  "$cc" -O2 -fPIC -shared -pthread -Wl,--no-undefined,-z,max-page-size=16384,-soname,lib"$lib".so \
    -Iusb/libusb -I"$out" "$@" -llog -lm -o "$out/lib$lib.so"
}
build_usb_lib usb1.0 -Iusb/android -Iusb/libusb/os -fvisibility=hidden \
  usb/libusb/{core,descriptor,hotplug,io,sync,strerror}.c usb/libusb/os/{linux_usbfs,events_posix,threads_posix,linux_netlink}.c
build_usb_lib airspy air/libairspy/src/*.c "$out/libusb1.0.so"
build_usb_lib airspyhf hf/libairspyhf/src/*.c "$out/libusb1.0.so"
build_usb_lib hydrasdr hydra/libhydrasdr/src/*.c "$out/libusb1.0.so"
build_usb_lib hackrf -Ihack/host/libhackrf/src "$here/hackrf_fd.c" "$out/libusb1.0.so"
