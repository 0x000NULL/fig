# Changelog

## v1.0.1 — 2026-10-15

- Movies no longer tear. The MDEC (the movie decoder) now takes time to decode, as the
  hardware does. Before, movies in Final Fantasy VII, Final Fantasy IX, Tekken 3 and other
  games showed pieces of the next strip of the picture over the current one.
- **Save states from v1.0.0 won't load.** The machine's state format changed with the decoder's
  timing. The desktop player says a slot is from an older version, and the mobile apps start the
  game fresh from its memory card. Memory-card saves are not affected.

## v1.0.0 — 2026-10-08

- CHD disc images (`.chd`, as `chdman createcd` makes them) play on the desktop and show in the
  library.
- `.m3u` playlists: a multi-disc game listed in one is a single library entry, and F3 puts its
  next disc in the drive.

## v0.2.0 — 2026-10-08

- **Save states from v0.1.x won't load.** The machine's timing changed, so the state format did
  too: the player says a slot is from an older version and starts the game fresh. Memory-card
  saves are not affected.
- Timing closer to the hardware: memory and device access costs, the CPU's write queue, DMA that
  runs alongside the CPU (blocks, command lists and chopping), and CD-ROM seek and Init times.
- Faster: memory reads and writes take a quicker path, polygons are drawn a row at a time, and
  movies no longer churn the heap.
- The desktop player plugs in a DualShock by default (Settings › Controller; Digital is the
  other choice). F8 is its Analog button; in analog mode the gamepad's sticks are the
  DualShock's. Games that vibrate shake your gamepad when it has motors, each motor at its own
  strength (Settings › Rumble). Not yet checked on a real pad.

## v0.1.1 — 2026-10-08

- PAL games now run at full speed, on the desktop and through fig-ffi for the mobile apps.
  v0.1.0 ran them at half speed in the apps and at about 60% on the desktop.
- Metal Gear Solid plays in the dock, through its first codec call.
- Disc swaps are verified on Final Fantasy VII and Metal Gear Solid: a new game on disc 2 asks
  for disc 1, and the game goes on from it.
- Final Fantasy VII plays its first battle.
- Spyro the Dragon's PAL release (Europe, Australia) plays at 50 Hz.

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
