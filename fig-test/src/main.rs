//! `fig-test`: boot a disc or EXE headless, print what booted, hash or dump the picture.
//! Exit status: 0 pass, 1 a check failed (`--expect`), 2 error (bad image, I/O).

use clap::Parser;
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Parser)]
#[command(about = "Fig's headless test harness")]
struct Args {
    /// A disc image (.cue, .iso, .bin) or a PS-X EXE.
    image: PathBuf,
    /// Print the boot line and exit.
    #[arg(long)]
    boot: bool,
    /// Frames to run.
    #[arg(long, default_value_t = 60)]
    frames: u32,
    /// Write the final picture as a PNG.
    #[arg(long)]
    png: Option<PathBuf>,
    /// Input script (TOML, see `fig_test::InputScript`).
    #[arg(long)]
    input: Option<PathBuf>,
    /// Also write `<png stem>-<frame>.png` at these frames.
    #[arg(long, value_delimiter = ',')]
    shots: Vec<u32>,
    /// With --shots and --png: also write main RAM (2 MB) as `<png stem>-<frame>.ram`.
    #[arg(long)]
    ram: bool,
    /// Load this save state (taken from the same image with --state-out) before running; frame
    /// numbers continue from the state's.
    #[arg(long)]
    state_in: Option<PathBuf>,
    /// Write a save state at the end of the run.
    #[arg(long)]
    state_out: Option<PathBuf>,
    /// Insert this memory card image (128 KB) in slot 1 before running.
    #[arg(long)]
    card_in: Option<PathBuf>,
    /// Write slot 1's memory card image at the end of the run.
    #[arg(long)]
    card_out: Option<PathBuf>,
    /// Expected frame hash (16 hex digits); a mismatch exits 1.
    #[arg(long)]
    expect: Option<String>,
    /// Print what the guest printed (kernel TTY) at the end.
    #[arg(long)]
    tty: bool,
    /// Log every kernel call to the TTY.
    #[arg(long)]
    trace_kernel: bool,
    /// Disassemble main RAM at the end: ADDR:COUNT in hex (e.g. 800672a0:40).
    #[arg(long)]
    disasm: Option<String>,
    /// Log CD-ROM register writes and responses (printed with --tty).
    #[arg(long)]
    trace_cd: bool,
    /// Write all of VRAM (1024x512) as a PNG at the end.
    #[arg(long)]
    vram: Option<PathBuf>,
    /// Compare VRAM at the end with a hardware dump (ps1-tests vram.png); differences exit 1.
    #[arg(long)]
    vram_ref: Option<PathBuf>,
    /// Change discs after a frame, as a player does (Psx::swap_disc): FRAME:PATH, repeatable.
    #[arg(long)]
    swap: Vec<String>,
    /// Write the sound as a 44.1 kHz stereo WAV (from --wav-from on).
    #[arg(long)]
    wav: Option<PathBuf>,
    /// The frame the WAV starts at (frames before it are dropped).
    #[arg(long, default_value_t = 0)]
    wav_from: u32,
}

/// A 16-bit stereo PCM WAV.
fn write_wav(path: &std::path::Path, frames: &[[i16; 2]]) -> std::io::Result<()> {
    let data = (frames.len() * 4) as u32;
    let mut b = Vec::with_capacity(44 + data as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&44_100u32.to_le_bytes());
    b.extend_from_slice(&(44_100u32 * 4).to_le_bytes());
    b.extend_from_slice(&4u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data.to_le_bytes());
    for f in frames {
        b.extend_from_slice(&f[0].to_le_bytes());
        b.extend_from_slice(&f[1].to_le_bytes());
    }
    std::fs::write(path, b)
}

fn run(args: &Args) -> anyhow::Result<bool> {
    let mut psx = fig_test::open(&args.image)?;
    psx.sys.kernel.trace = args.trace_kernel;
    if args.trace_cd {
        psx.sys.cdrom.trace = Some(String::new());
    }
    println!("{}", fig_test::boot_line(&args.image, &psx));
    if args.boot {
        return Ok(true);
    }
    let script = match &args.input {
        Some(p) => fig_test::InputScript::load(p)?,
        None => fig_test::InputScript::default(),
    };
    if let Some(p) = &args.card_in {
        psx.sys.sio0.cards[0] = fig_core::sio::Card::with_data(&std::fs::read(p)?);
    }
    let first = match &args.state_in {
        Some(p) => {
            psx.load_state(&std::fs::read(p)?).map_err(anyhow::Error::msg)?;
            psx.frame as u32
        }
        None => 0,
    };
    let start = std::time::Instant::now();
    let mut shot_err = None;
    let mut swaps = Vec::new();
    for spec in &args.swap {
        let (f, p) = spec.split_once(':').ok_or_else(|| anyhow::anyhow!("--swap FRAME:PATH"))?;
        swaps.push((f.parse::<u32>()?, fig_test::open_disc(std::path::Path::new(p))?));
    }
    let mut sound: Vec<[i16; 2]> = Vec::new();
    let mut chunk = Vec::new();
    fig_test::run_with_input_from(&mut psx, &script, first, args.frames, |f, p| {
        while let Some(i) = swaps.iter().position(|(at, _)| *at == f) {
            let (_, disc) = swaps.remove(i);
            p.swap_disc(disc);
        }
        if args.wav.is_some() {
            p.drain_audio(&mut chunk);
            if f > args.wav_from {
                sound.extend_from_slice(&chunk);
            }
            chunk.clear();
        }
        if args.shots.contains(&f) {
            if let Some(base) = &args.png {
                let stem = base.file_stem().unwrap_or_default().to_string_lossy();
                let path = base.with_file_name(format!("{stem}-{f}.png"));
                if let Err(e) = fig_test::write_png(p, &path) {
                    shot_err.get_or_insert(e);
                }
                if args.ram
                    && let Err(e) = std::fs::write(path.with_extension("ram"), &p.sys.mem.ram[..])
                {
                    shot_err.get_or_insert(e.into());
                }
            }
            println!("shot {f}: {:016x}", fig_test::frame_hash(p));
        }
    })?;
    if let Some(e) = shot_err {
        return Err(e);
    }
    let dt = start.elapsed().as_secs_f64();
    if let Some(p) = &args.card_out {
        std::fs::write(p, &psx.sys.sio0.cards[0].data)?;
    }
    if let Some(p) = &args.state_out {
        std::fs::write(p, psx.save_state())?;
    }
    if let Some(p) = &args.png {
        fig_test::write_png(&psx, p)?;
    }
    if let Some(p) = &args.wav {
        write_wav(p, &sound)?;
        let peak = sound.iter().flat_map(|f| f.iter()).map(|v| v.unsigned_abs()).max().unwrap_or(0);
        println!("wav: {} frames, peak {peak}", sound.len());
    }
    if let Some(t) = &psx.sys.cdrom.trace {
        print!("{t}");
    }
    if args.tty {
        print!("{}", psx.tty());
        println!("--- end of tty ---");
    }
    if let Some(spec) = &args.disasm {
        let (at, n) = spec.split_once(':').ok_or_else(|| anyhow::anyhow!("--disasm ADDR:COUNT"))?;
        let at = u32::from_str_radix(at.trim_start_matches("0x"), 16)?;
        for i in 0..u32::from_str_radix(n, 16)? {
            let pc = at.wrapping_add(4 * i);
            let o = (pc & 0x1F_FFFC) as usize;
            let op = u32::from_le_bytes(psx.sys.mem.ram[o..o + 4].try_into().unwrap());
            println!("{pc:08x}: {op:08x}  {}", fig_core::cpu::disasm::disasm(op, pc));
        }
    }
    if let Some(h) = &psx.sys.kernel.halted {
        println!("halted: {h}");
    }
    if let Some(p) = &args.vram {
        fig_test::write_vram_png(&psx, p)?;
    }
    let mut vram_ok = true;
    if let Some(r) = &args.vram_ref {
        let diff = fig_test::vram_diff(&psx, &fig_test::load_vram_png(r)?);
        println!("vram: {} pixels differ from {}", diff.len(), r.display());
        for (x, y, got, want) in diff.iter().take(12) {
            println!("  ({x},{y}): {got:04x}, want {want:04x}");
        }
        vram_ok = diff.is_empty();
    }
    let hash = format!("{:016x}", fig_test::frame_hash(&psx));
    println!("frames={} hash={hash} pc={:08x} ({:.1} fps)", args.frames, psx.cpu.pc, (args.frames - first) as f64 / dt.max(1e-9));
    Ok(vram_ok
        && match &args.expect {
            Some(want) => {
                let ok = want.eq_ignore_ascii_case(&hash);
                if !ok {
                    println!("FAIL: expected {want}");
                }
                ok
            }
            None => true,
        })
}

fn main() -> ExitCode {
    let args = Args::parse();
    match run(&args) {
        Ok(true) => ExitCode::from(0),
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::from(2)
        }
    }
}
