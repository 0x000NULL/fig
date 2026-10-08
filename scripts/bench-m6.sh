#!/usr/bin/env bash
# The M6 speed gate: `fig --bench` on each exit title, best of two runs. Each row runs from a cold
# boot to a fixed frame with its input script and must end on the expected frame hash (the core
# is deterministic, so the hash is the same on every machine). Gate: fps >= 59.83 and
# p99 <= 16.7 ms (the 99th percentile frame time over frames 61..N); worst and worst60 are
# reported, not gated.
#
#   scripts/bench-m6.sh ROMS      # ROMS: the folder holding the six disc folders (FIG_ROMS)
#
# It builds the shipped profile first (`--profile dist`: fat LTO, one codegen unit, as release.yml
# does). Do not bench `--release`: its 16 codegen units move whole rows by 7-14% on code layout
# alone (M8: the texel hoist read -7 to -14% on the A18 under --release, +0.6 to +1.6% under dist).
set -euo pipefail
roms="${1:?usage: scripts/bench-m6.sh ROMS}"
cd "$(dirname "$0")/.."
cargo build --profile dist -p fig-frontend
fig=target/dist/fig
[ -x "$fig" ] || fig=target/dist/fig.exe

# frames | input script ("-" for none) | cue | expected hash | what is on screen at the end
rows=(
  "12200|tests/inputs/sotn-save.toml|Castlevania - Symphony of the Night (USA)/Castlevania - Symphony of the Night (USA).cue|e3d052b3b3ea9546|SotN in play: Richter against Dracula's second form"
  "3400|tests/inputs/crash-play.toml|Crash Bandicoot (USA)/Crash Bandicoot (USA).cue|45f9dd0a5338ff89|Crash in play: N. Sanity Beach (compat jungle-path)"
  "6300|tests/inputs/spyro-play.toml|Spyro the Dragon (USA)/Spyro the Dragon (USA).cue|c9fa9ca17d9fcc9a|Spyro in play: Nestor freed (compat nestor)"
  "7200|tests/inputs/ff7-opening.toml|Final Fantasy VII (USA) (Disc 1)/Final Fantasy VII (USA) (Disc 1).cue|6a51a61457114a32|FF7 opening FMV: the reactor (compat reactor)"
  "6000|-|Metal Gear Solid (USA) (Disc 1) (v1.1)/Metal Gear Solid (USA) (Disc 1) (v1.1).cue|f994f707d805e615|MGS scene: the opening briefing"
  "3600|tests/inputs/tekken3-fight.toml|Tekken 3 (USA)/Tekken 3 (USA).cue|c7f8162c425c9f0b|Tekken 3 in a fight: Xiaoyu against Eddy (M7: Arcade picks him now)"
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
