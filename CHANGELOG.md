# Changelog

## Unreleased

Fig, a PlayStation emulator written from scratch in Rust from public documentation (psx-spx and
the R3000 manuals). It needs only a disc image: it boots the disc directly with its own kernel,
so no BIOS file is involved. Not yet released; v0.1.0 comes with the SPU (M6).

- The CPU, the kernel, the GPU, the CD-ROM drive, the GTE and the MDEC.
- Castlevania: Symphony of the Night plays to a save and back; Crash Bandicoot and Spyro the
  Dragon play; Final Fantasy VII's opening movie plays. No sound yet.
- The desktop player: library, pause panel, save states, rewind, gamepads, memory cards.
