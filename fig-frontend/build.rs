//! Windows: embed `docs/branding/icons/fig.ico` and a version block into the exe so Explorer
//! and the taskbar show the mark (`basket_build::windows_icon`). Everywhere else this does
//! nothing. A missing resource compiler (`rc.exe` / `windres`) only warns.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    basket_build::windows_icon("../docs/branding/icons/fig.ico", "Fig", "Fig, a PlayStation emulator");
}
