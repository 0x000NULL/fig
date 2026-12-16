# Fig

Fig is a PlayStation (PS1) emulator for Windows, macOS and Linux. It's part of Fruit Basket: 15 console
emulators and one launcher. No BIOS file needed.

<img src="docs/media/hero.gif" alt="Fig running Crash Bandicoot" width="480">

[![Download the Fruit Basket launcher](https://img.shields.io/badge/download-Fruit%20Basket%20launcher-c0392b)](https://projects.ethanaldrich.net/fruit-basket/launcher/) [![Latest release](https://img.shields.io/github/v/release/0x000NULL/fig?label=release)](https://github.com/0x000NULL/fig/releases/latest) [![GitHub downloads](https://img.shields.io/github/downloads/0x000NULL/fig/total?label=GitHub%20downloads)](https://github.com/0x000NULL/fig/releases) [![License: MIT](https://img.shields.io/github/license/0x000NULL/fig)](LICENSE)

Or download Fig alone: https://projects.ethanaldrich.net/fruit-basket/fig/ · Compatibility list: https://projects.ethanaldrich.net/fruit-basket/fig/compat.txt.html

Write-up: [Writing a PlayStation emulator that needs no BIOS](https://ethanaldrich.org/blog/fig-no-bios)

Fig is Fruit Basket No. 4. It's a PlayStation emulator written from scratch in Rust. It only plays discs, and
it never uses a BIOS. Fig boots the disc directly and high-level emulates the kernel.

`QUICKSTART.md` has the keys, the files it opens and how to run it. `CHANGELOG.md` has what changed.
`CONTRIBUTING.md` has building, testing and the project's rules. Compatibility is in `docs/COMPAT.md`. The
sources Fig is written from are in `docs/SOURCES.md`.

```
cargo run --release -p fig-frontend -- --headless --frames 60 --dump out.png <disc.cue|program.exe>
```

## How it's built

Most of this code is written by an AI coding agent. I set the rules it works under and the
documents it can use. I write some of the code myself and review the rest. I test the builds by
hand and decide what ships. `docs/SOURCES.md` lists what it's written from, and
`docs/COMPAT.md` lists what was tested.

## Licence

MIT licensed (see `LICENSE`). The Fruit Basket and Fig names, marks and icons are not covered
by the MIT License. See `NOTICE`.
