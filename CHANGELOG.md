# Changelog

## v0.1.0 — 2026-10-08

Fig, a PlayStation emulator written from scratch in Rust from public documentation (psx-spx and
the R3000 manuals). It needs only a disc image: it boots the disc directly with its own kernel,
so no BIOS file is involved. The first release.

- The CPU, the kernel, the GPU, the CD-ROM drive, the GTE, the MDEC and the SPU.
- Sound: 24 voices with ADSR and reverb, CD audio tracks and XA-ADPCM music and speech, at
  44.1 kHz.
- Castlevania: Symphony of the Night plays to a save and back; Crash Bandicoot and Spyro the
  Dragon play; Final Fantasy VII plays its opening movie into the bombing mission; Tekken 3
  fights; Metal Gear Solid plays its opening briefing.
- The desktop player: library, pause panel, save states, rewind, gamepads, memory cards.
- For the mobile apps (CORE-ABI v1.3): the DualShock with its analog mode, config protocol and
  both rumble motors.
