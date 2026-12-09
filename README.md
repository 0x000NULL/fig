# Fig

Fruit Basket No. 4: a from-scratch PlayStation emulator in Rust. Discs only, with no BIOS
ever: Fig direct-boots the disc and high-level emulates the kernel.

See `CHANGELOG.md`, `QUICKSTART.md` (keys, files, running it) and `CONTRIBUTING.md` (building,
testing and the project's rules). Compatibility is in `docs/COMPAT.md`, and the sources Fig is
written from are in `docs/CLEAN-ROOM.md`.

```
cargo run --release -p fig-frontend -- --headless --frames 60 --dump out.png <disc.cue|program.exe>
```

MIT licensed (see `LICENSE`). The Fruit Basket and Fig names, marks and icons are not covered
by the MIT License; see `NOTICE`.
