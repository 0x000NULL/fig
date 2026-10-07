//! Fig's C ABI for the Fruit Basket mobile apps (prefix `fb_fig_`): CORE-ABI v1.0/v1.1 plus
//! Fig's v1.3 additions, frozen 2026-10-07 in `docs/ffi-v1.3.md` (a per-frame size in a
//! 640x512 buffer that always fills 4:3, buttons L2/R2/L3/R3/Analog, pads and axes, discs from
//! `FbFile` callbacks with swap, two memory cards, states without media). Implemented from M5.
//! Never add frontend dependencies here: the crate must build for aarch64-apple-ios(-sim) and
//! aarch64-linux-android.

/// The CORE-ABI minor version the apps link today (v1.2); Fig's additions become v1.3.
pub const ABI_MINOR: u32 = 2;

/// The core's version string, for the apps' about screens.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The largest picture the core can hand over: 640x512 RGBA (VRAM height; docs/ffi-v1.3.md).
pub const MAX_FRAME_BYTES: usize = 640 * 512 * 4;

#[cfg(test)]
mod tests {
    #[test]
    fn the_core_links() {
        let psx = fig_core::Psx::new();
        let (w, h) = psx.display_size();
        assert!((w * h * 4) as usize <= super::MAX_FRAME_BYTES);
    }
}
