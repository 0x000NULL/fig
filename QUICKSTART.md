# Fig: quick start

Fig is a PlayStation emulator, Fruit Basket No. 4. It has its own library, a pause panel, save-state slots,
rewind, fast-forward and resume where you left off. It plays disc images:
- a `.cue` with its `.bin` tracks (one file or one per track)
- a `.chd` (as `chdman createcd` makes it)
- a lone `.iso` or `.bin`
- an `.m3u` playlist of a multi-disc game's discs (one per line, relative to it)
- a PS-X EXE

You don't need a BIOS file, because Fig boots the disc directly and runs its own kernel.

## Run it

- Windows: unzip, then double-click `fig.exe` or run it from a terminal.
- macOS (x64 and arm64): run `tar xzf fig-*.tar.gz`, then `./fig`.
  - The binary isn't notarised, so the first launch may need *System Settings › Privacy &
    Security › Open Anyway*.
- Linux: run `tar xzf fig-*.tar.gz`, then `./fig`. It needs ALSA (`libasound2`) and an X11 or
  XWayland display.

If you run it with no arguments, the library opens. Add your game folder in *Settings › System*,
or give it on the command line:

```
fig --library "D:\Games\PS1"
fig "D:\Games\PS1\Some Game (USA)\Some Game (USA).cue"   # play straight away
fig --slot 2 "Some Game.cue"                    # start from save-state slot 2 (1-8)
fig --no-resume "Some Game.cue"                 # start fresh, without the resume point
fig --fullscreen --exit-on-quit "Some Game.cue" # for launchers and the couch
```

`--fullscreen` is for that run only (nothing is saved). `--exit-on-quit` makes Quit in the pause panel close
the program instead of opening the library.

## The picture

Every PlayStation mode is shown at 4:3, as a TV shows it. That's 256 to 640 pixels wide, and 240 or
480 lines. Integer scaling scales the 240-line picture by whole steps.

## Keys (defaults, rebindable in Settings)

| PlayStation | Keyboard | Gamepad |
|---|---|---|
| D-pad | arrows | D-pad |
| Cross / Circle / Triangle / Square | X / Z / S / A | South / East / North / West |
| L1 / R1 | Q / W | bumpers |
| L2 / R2 | 1 / 3 | triggers |
| L3 / R3 | E / R | stick clicks |
| Select / Start | Right Shift / Enter | Select / Start |

Other keys:
- Esc pause, Tab fast-forward, Backspace (held) rewind, N frame step (paused)
- F5 save state, F7 load state, F2 the states screen
- F3 the next disc of a multi-disc game
- F6 write the memory card now, F4 reset
- F11 full screen, F12 screenshot

## Files

Memory card 1 is one card per game: `<data dir>/fig/cards/<game>.mcd`. It's raw 128 KB
(`%APPDATA%\fig\cards` on Windows). The discs of a multi-disc game share it. Save states go next
to the disc as `<game>.s<N>.state`, each with a picture. Slot 9 is the resume point. A save state
never rolls the memory card back.

## What runs

`docs/COMPAT.md` lists every game and test checked. Sound is the console's own, at 44.1 kHz: the SPU's 24
voices with reverb, CD audio tracks, and XA streamed music and speech. The volume and
the output device are in *Settings › Controls · Screen & sound*.

The desktop player plugs in a digital pad (the SCPH-1080) in port 1. The analog DualShock, its
sticks and rumble come with the mobile apps.
