#!/bin/sh
# Build Fig's own test EXEs (tests/roms, MIT) into <tests dir>/fig (CI; scripts/build-test-roms.ps1
# is the Windows twin, with the same pins). Needs curl, sha256sum, unzip, cmake, ninja.
#   sh scripts/build-test-roms.sh <tests dir>
#
# The toolchain is PSn00bSDK v0.24's prebuilt Linux release (libpsn00b MPL-2.0, GCC 12.3 GPLv3),
# SHA-256 pinned in scripts/psn00bsdk-pin.txt and cached in <tests dir>/psn00bsdk. It is used only
# to build the EXEs; nothing of it is linked into Fig.
set -eu
DIR="$1"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
mkdir -p "$DIR"
DIR="$(cd "$DIR" && pwd)"
PIN="$(grep -E '^PSn00bSDK-0.24-Linux.zip ' "$ROOT/scripts/psn00bsdk-pin.txt")"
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

BUILD="$DIR/fig-build"
rm -rf "$BUILD"
PATH="$SDK/bin:$PATH" cmake -G Ninja -S "$ROOT/tests/roms" -B "$BUILD" \
    -DCMAKE_TOOLCHAIN_FILE="$SDK/lib/libpsn00b/cmake/sdk.cmake" -DPSN00BSDK_TC="$SDK" \
    -DCMAKE_BUILD_TYPE=Release -Wno-dev >/dev/null
PATH="$SDK/bin:$PATH" cmake --build "$BUILD"
mkdir -p "$DIR/fig"
cp "$BUILD"/*.exe "$DIR/fig/"
ls -l "$DIR/fig"
