//! Fig: Fruit Basket No. 4, a PlayStation emulator. The desktop player for fig-core: minifb
//! window, cpal audio, gilrs gamepads, and the GUI of the Fruit Basket emulators (library, the
//! game window with its pause panel, save states, settings) on the shared `fruit-basket` crates.
//!
//! Layout: `app` (screens and the game session), `ui` (basket-ui: window-resolution rendering),
//! `window` (minifb, input snapshot, full screen), `input` (pad 1's button mask), `glue`
//! (fig-core behind the generic traits: the 4:3 picture, memory card 1, the discs of a set),
//! `pixels` (BGR555 and the brand marks), `debug_ui` (hotkeys, register dump, screenshots, title
//! bar), `config` (CLI + constants).
//!
//! `--headless --frames N [--input s.toml] [--dump out.png] <disc.cue|exe>` runs without a
//! window and prints the frame hash (`fig-test`'s; exit code 0, or 2 on an error); `--bench N
//! [--input s.toml] <disc>` measures the core's speed in one line: `bench <title> frames=N fps=F
//! speed=Sx worst=Wms worst60=Wms p99=Wms p999=Wms hash=H` (worst60, p99 and p999 over frames
//! 61..N: steady play without the disc's boot-time loading).
//!
//! Default keys (pad 1, a digital pad): X=CROSS Z=CIRCLE S=TRIANGLE A=SQUARE Q=L1 W=R1 1=L2
//! 3=R2 E=L3 R=R3 RShift=SELECT Enter=START arrows=D-pad. Esc pause; F5 save state; F7 load
//! state; Tab fast forward; F3 next disc (multi-disc games); F11 full screen; F2 save states; F4
//! reset; F6 write the memory card now; N frame step (paused); Backspace (held) rewind; F10 dump
//! registers; F12 screenshot. Gamepad by position: South=CROSS East=CIRCLE North=TRIANGLE
//! West=SQUARE, bumpers L1/R1, triggers L2/R2, stick clicks L3/R3, Start, Select (Back), D-pad.
//! Keys and pad buttons are rebindable in Settings.
//!
//! Memory card 1 is `<data dir>/fig/cards/<game>.mcd` (raw 128 KB, one per game, shared by the
//! discs of a set; `%APPDATA%\fig\cards` on Windows); slot 2 is empty. Nothing is written beside
//! the discs but the save states the launcher contract names there (`<stem>.sN.state`/`.png`).

mod app;
mod brand;
mod config;
mod debug_ui;
mod glue;
mod input;
mod overlay;
mod pixels;
mod render_tests;
mod rewind;
mod screens;
mod settings;
mod window;

// the generic half of the frontend (fruit-basket), under the module names Crabapple uses
use basket_app::{audio, icon, library, pacing, prefs, saves, slots};
use basket_ui as ui;

use anyhow::{Result, anyhow};
use clap::Parser;
use config::Cli;
use std::process::ExitCode;
use std::time::Instant;

/// macOS: ask the scheduler for the performance cores. The emulation runs on this thread, and
/// at the default QoS it can be parked on an efficiency core or preempted for tens of
/// milliseconds. The iOS app's emulation thread does the same.
#[cfg(target_os = "macos")]
fn performance_cores() {
    unsafe extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;
    // SAFETY: plain FFI call on the current thread with constant arguments.
    let r = unsafe { pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0) };
    if r != 0 {
        eprintln!("warning: could not raise the thread's QoS ({r})");
    }
}

fn main() -> ExitCode {
    #[cfg(target_os = "macos")]
    performance_cores();
    let cli = Cli::parse();
    let r = if cli.headless {
        headless(&cli)
    } else if cli.bench.is_some() {
        bench(&cli)
    } else {
        run(&cli)
    };
    match r {
        Ok(()) => ExitCode::from(0),
        Err(e) => {
            eprintln!("fig: {e:#}");
            ExitCode::from(2)
        }
    }
}

fn input_script(cli: &Cli) -> Result<fig_test::InputScript> {
    Ok(match &cli.input {
        Some(p) => fig_test::InputScript::load(p)?,
        None => fig_test::InputScript::default(),
    })
}

/// `--headless`: run the disc for `--frames`, print the frame hash, optionally dump the picture.
fn headless(cli: &Cli) -> Result<()> {
    let rom = cli.rom.as_ref().ok_or_else(|| anyhow!("--headless needs a disc image or EXE"))?;
    let mut psx = fig_test::open(rom)?;
    let script = input_script(cli)?;
    fig_test::run_with_input(&mut psx, &script, cli.frames, |_, _| {})?;
    if let Some(p) = &cli.dump {
        fig_test::write_png(&psx, p)?;
    }
    println!("{:016x}", fig_test::frame_hash(&psx));
    Ok(())
}

/// `--bench N`: N frames unpaced (the picture taken and the sound drained every frame, as when
/// playing), then one line: title, frames, emulated fps, speed against the console, the worst
/// frame time (overall and after frame 60), the 99th and 99.9th percentile frame times after
/// frame 60, the frame hash.
fn bench(cli: &Cli) -> Result<()> {
    let rom = cli.rom.as_ref().ok_or_else(|| anyhow!("--bench needs a disc image or EXE"))?;
    let frames = cli.bench.unwrap_or(600);
    let mut console = glue::Console::open(rom)?;
    let script = input_script(cli)?;
    let mut sound = Vec::new();
    let (mut worst, mut worst60) = (0f64, 0f64);
    let mut steady = Vec::with_capacity(frames as usize);
    let t0 = Instant::now();
    let mut last = t0;
    for f in 1..=frames {
        // fig-test's frame numbering: frame f's buttons come from script frame f - 1.
        console.set_buttons(script.buttons(f - 1)?);
        console.run_frame();
        console.drain_audio(&mut sound);
        sound.clear();
        let now = Instant::now();
        let dt = (now - last).as_secs_f64();
        worst = worst.max(dt);
        if f > 60 {
            worst60 = worst60.max(dt);
            steady.push(dt);
        }
        last = now;
    }
    let dt = t0.elapsed().as_secs_f64();
    steady.sort_by(f64::total_cmp);
    let pct = |p: f64| -> f64 {
        if steady.is_empty() {
            return 0.0;
        }
        let i = ((steady.len() as f64 * p).ceil() as usize).clamp(1, steady.len()) - 1;
        steady[i] * 1000.0
    };
    let title = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    println!(
        "bench {title:?} frames={frames} fps={:.1} speed={:.2}x worst={:.2}ms worst60={:.2}ms p99={:.2}ms p999={:.2}ms hash={:016x}",
        frames as f64 / dt,
        frames as f64 / dt / config::fps(console.psx.pal()),
        worst * 1000.0,
        worst60 * 1000.0,
        pct(0.99),
        pct(0.999),
        fig_test::frame_hash(&console.psx)
    );
    Ok(())
}

/// The windowed player.
fn run(cli: &Cli) -> Result<()> {
    let mut app = app::App::new(cli)?;
    let (w, h) = app.initial_window_size();
    let title = match &app.session {
        Some(s) => s.title(),
        None => config::APP_NAME.to_string(),
    };
    if app.session.is_none() {
        println!("library: {} folder(s)", app.library.folders().len());
    }
    let mut video = if cli.fullscreen { window::Video::new_fullscreen(&title, w, h)? } else { window::Video::new(&title, w, h)? };
    video.set_brand_icon(app::App::cache_dir().as_deref());
    let (vw, vh) = video.size();
    println!("window: {vw}x{vh}{}", if cli.fullscreen { " (fullscreen)" } else { "" });
    let mut pads = basket_app::pads::Gamepads::new(app.settings.ports());

    while video.is_open() && !app.quit {
        let polls = pads.poll_ports(&[&app.padmap]);
        app.pad_axes = pads.axes(0);
        let input = video.gather_input(&app.keymap, &polls, Instant::now());
        app.update(&input, &video)?;
        if app.quit {
            break;
        }
        if app.fullscreen_request {
            app.fullscreen_request = false;
            let on = !video.is_fullscreen();
            if let Err(e) = video.set_fullscreen(on) {
                eprintln!("full screen: {e:#}");
            }
        }
        if app.settings_dirty {
            app.apply_settings();
            pads.set_ports(app.settings.ports());
        }
        app.render(&mut video)?;
        app.pace();
        // after the frames this pass played (fast forward plays several)
        if let Some((strong, weak)) = app.take_rumble() {
            pads.set_rumble_dual(0, strong, weak);
        }
    }
    let size = video.windowed_size();
    app.shutdown(size);
    Ok(())
}
