#!/bin/sh
# Fetch the public PS1 test programs into a tests directory (CI; scripts/fetch-tests.ps1 is the
# Windows twin, with the same pins). Needs curl, sha256sum, unzip; tar and ninja for the own EXEs
# (CMake is fetched, pinned).
#   sh scripts/fetch-tests.sh <tests dir>
#
# - JaCzekanski/ps1-tests (MIT) release build-158 (2021-04-22): tests.zip, SHA-256 pinned, into
#   <tests dir>/ps1-tests. Its prebuilt diffvram tools are not unpacked (never run).
# - SingleStepTests/r3000 (MIT) at scripts/sst-pin.txt into <tests dir>/r3000 (24 MB).
set -eu
DIR="$1"
mkdir -p "$DIR"
PS1_TESTS_URL=https://github.com/JaCzekanski/ps1-tests/releases/download/build-158/tests.zip
PS1_TESTS_SHA=5de0e82854c1a511697a7ade381c2d778ec4b2fff4a7d7ac79e8098c35eb859b

if [ -f "$DIR/ps1-tests/.fig-pin" ] && [ "$(cat "$DIR/ps1-tests/.fig-pin")" = "$PS1_TESTS_SHA" ]; then
    echo "ps1-tests: cached"
else
    tmp="$(mktemp -d)"
    curl -fsSL --retry 3 -o "$tmp/tests.zip" "$PS1_TESTS_URL"
    echo "$PS1_TESTS_SHA  $tmp/tests.zip" | sha256sum -c --quiet - || { echo "ps1-tests: checksum mismatch" >&2; exit 1; }
    rm -rf "$DIR/ps1-tests"
    mkdir -p "$DIR/ps1-tests"
    unzip -q "$tmp/tests.zip" -d "$DIR/ps1-tests"
    rm -rf "$DIR/ps1-tests/tools" "$tmp"
    echo "$PS1_TESTS_SHA" > "$DIR/ps1-tests/.fig-pin"
    echo "ps1-tests: build-158"
fi

SST="$(head -n1 "$(dirname "$0")/sst-pin.txt")"
if [ "$(git -C "$DIR/r3000" rev-parse -q --verify HEAD 2>/dev/null)" != "$SST" ]; then
    rm -rf "$DIR/r3000"
    git init -q "$DIR/r3000"
    git -C "$DIR/r3000" remote add origin https://github.com/SingleStepTests/r3000.git
    git -C "$DIR/r3000" fetch -q --depth 1 origin "$SST"
    git -C "$DIR/r3000" checkout -q --detach FETCH_HEAD
    echo "r3000 SST: $SST"
else
    echo "r3000 SST: cached"
fi

# Fig's own test EXEs (tests/roms), built with the pinned PSn00bSDK into <tests dir>/fig.
sh "$(dirname "$0")/build-test-roms.sh" "$DIR"
