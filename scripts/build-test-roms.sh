#!/bin/sh
# Build Fig's own test EXEs (tests/roms, MIT) into <tests dir>/fig (CI; scripts/build-test-roms.ps1
# is the Windows twin, with the same pins). Needs curl, sha256sum, unzip, tar, ninja.
#   sh scripts/build-test-roms.sh <tests dir>
#
# The toolchain is PSn00bSDK v0.24's prebuilt Linux release (libpsn00b MPL-2.0, GCC 12.3 GPLv3),
# SHA-256 pinned in scripts/rom-toolchain-pin.txt and cached in <tests dir>/psn00bsdk. It is used only
# to build the EXEs; nothing of it is linked into Fig.
set -eu
DIR="$1"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$DIR"
DIR="$(cd "$DIR" && pwd)"
PIN="$(grep -E '^PSn00bSDK-0.24-Linux.zip ' "$ROOT/scripts/rom-toolchain-pin.txt")"
SDK_ZIP="${PIN%% *}"
SDK_SHA="${PIN##* }"
SDK_URL="https://github.com/Lameguy64/PSn00bSDK/releases/download/v0.24/$SDK_ZIP"
SDK="$DIR/psn00bsdk/PSn00bSDK-0.24-Linux"

if [ -f "$DIR/psn00bsdk/.fig-pin" ] && [ "$(cat "$DIR/psn00bsdk/.fig-pin")" = "$SDK_SHA" ]; then
    echo "PSn00bSDK: cached"
else
    tmp="$(mktemp -d)"
    curl -fsSL --retry 3 -o "$tmp/$SDK_ZIP" "$SDK_URL"
    echo "$SDK_SHA  $tmp/$SDK_ZIP" | sha256sum -c --quiet - || { echo "PSn00bSDK: checksum mismatch" >&2; exit 1; }
    rm -rf "$DIR/psn00bsdk"
    mkdir -p "$DIR/psn00bsdk"
    unzip -q "$tmp/$SDK_ZIP" -d "$DIR/psn00bsdk"
    rm -rf "$tmp"
    # The release zip does not always carry the executable bits.
    chmod -R u+x "$SDK/bin" "$SDK/mipsel-none-elf/bin" "$SDK/libexec"
    echo "$SDK_SHA" > "$DIR/psn00bsdk/.fig-pin"
    echo "PSn00bSDK: v0.24"
fi

# The SDK needs CMake 3.21+; distribution packages can be older, so Kitware's release (BSD-3) is
# pinned beside the SDK and cached in <tests dir>/cmake.
CM_PIN="$(grep -E "^cmake-[0-9.]+-linux-$(uname -m)\.tar\.gz " "$ROOT/scripts/rom-toolchain-pin.txt")"
CM_TGZ="${CM_PIN%% *}"
CM_SHA="${CM_PIN##* }"
CM_VER="$(echo "$CM_TGZ" | sed 's/^cmake-\([0-9.]*\)-.*/\1/')"
CM="$DIR/cmake/${CM_TGZ%.tar.gz}"
if [ -f "$DIR/cmake/.fig-pin" ] && [ "$(cat "$DIR/cmake/.fig-pin")" = "$CM_SHA" ]; then
    echo "CMake: cached"
else
    tmp="$(mktemp -d)"
    curl -fsSL --retry 3 -o "$tmp/$CM_TGZ" "https://github.com/Kitware/CMake/releases/download/v$CM_VER/$CM_TGZ"
    echo "$CM_SHA  $tmp/$CM_TGZ" | sha256sum -c --quiet - || { echo "CMake: checksum mismatch" >&2; exit 1; }
    rm -rf "$DIR/cmake"
    mkdir -p "$DIR/cmake"
    tar -xzf "$tmp/$CM_TGZ" -C "$DIR/cmake"
    rm -rf "$tmp"
    echo "$CM_SHA" > "$DIR/cmake/.fig-pin"
    echo "CMake: $CM_VER"
fi

BUILD="$DIR/fig-build"
rm -rf "$BUILD"
PATH="$CM/bin:$SDK/bin:$PATH" cmake -G Ninja -S "$ROOT/tests/roms" -B "$BUILD" \
    -DCMAKE_TOOLCHAIN_FILE="$SDK/lib/libpsn00b/cmake/sdk.cmake" -DPSN00BSDK_TC="$SDK" \
    -DCMAKE_BUILD_TYPE=Release -Wno-dev >/dev/null
PATH="$CM/bin:$SDK/bin:$PATH" cmake --build "$BUILD"
mkdir -p "$DIR/fig"
cp "$BUILD"/*.exe "$DIR/fig/"
ls -l "$DIR/fig"
