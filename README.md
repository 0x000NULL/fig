# Fig

Fruit Basket No. 4: a from-scratch PlayStation emulator in Rust. Discs only, with no BIOS
ever: Fig direct-boots the disc and high-level emulates the kernel.

Work in progress; see `PROGRESS.md`. Compatibility is in `docs/COMPAT.md`, and the sources Fig is
written from are in `docs/CLEAN-ROOM.md`.

```
cargo run --release -p fig-frontend -- --headless --frames 60 --dump out.png <disc.cue|program.exe>
```

MIT licensed.
