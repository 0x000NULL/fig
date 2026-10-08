#!/usr/bin/env bash
# The M6 speed gate: `fig --bench` on each exit title, best of two runs. Each row runs from a cold
# boot to a fixed frame with its input script and must end on the expected frame hash (the core
# is deterministic, so the hash is the same on every machine). Gate: fps >= 59.83 and
# p99 <= 16.7 ms (the 99th percentile frame time over frames 61..N); worst and worst60 are
# reported, not gated.
#
#   scripts/bench-m6.sh ROMS      # ROMS: the folder holding the six disc folders (FIG_ROMS)
#
# Build first: cargo build --release -p fig-frontend
set -euo pipefail
roms="${1:?usage: scripts/bench-m6.sh ROMS}"
cd "$(dirname "$0")/.."
fig=target/release/fig
[ -x "$fig" ] || fig=target/release/fig.exe

# frames | input script ("-" for none) | cue | expected hash | what is on screen at the end
rows=(
  "12200|tests/inputs/sotn-save.toml|Castlevania - Symphony of the Night (USA)/Castlevania - Symphony of the Night (USA).cue|08697330c245d698|SotN in play: Richter against Dracula's second form"
  "3400|tests/inputs/crash-play.toml|Crash Bandicoot (USA)/Crash Bandicoot (USA).cue|94faa9780b4a67e6|Crash in play: N. Sanity Beach (compat jungle-path)"
  "6300|tests/inputs/spyro-play.toml|Spyro the Dragon (USA)/Spyro the Dragon (USA).cue|c9fa9ca17d9fcc9a|Spyro in play: Nestor freed (compat nestor)"
  "7200|tests/inputs/ff7-opening.toml|Final Fantasy VII (USA) (Disc 1)/Final Fantasy VII (USA) (Disc 1).cue|bb7461853428217c|FF7 opening FMV: the reactor (compat reactor)"
  "6000|-|Metal Gear Solid (USA) (Disc 1) (v1.1)/Metal Gear Solid (USA) (Disc 1) (v1.1).cue|9f9f51e31495bbd7|MGS scene: the opening briefing"
  "3600|tests/inputs/tekken3-fight.toml|Tekken 3 (USA)/Tekken 3 (USA).cue|734c3a6d3c4c21fa|Tekken 3 in a fight: Xiaoyu against Nina, round 2"
)

fail=0
for row in "${rows[@]}"; do
  IFS='|' read -r frames input cue want what <<<"$row"
  args=(--bench "$frames")
  [ "$input" = "-" ] || args+=(--input "$input")
  for run in 1 2; do
    line=$("$fig" "${args[@]}" "$roms/$cue")
    echo "run $run: $line"
    got=${line##*hash=}
    if [ "$got" != "$want" ]; then
      echo "  HASH MISMATCH ($what): got $got, want $want"
      fail=1
    fi
  done
done
exit $fail
