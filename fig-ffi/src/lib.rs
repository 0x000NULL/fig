//! Fig's C ABI for the Fruit Basket mobile apps (prefix `fb_fig_`). The surface is filled in from
//! M4, with a CORE-ABI v1.3 draft (`docs/ffi-v1.3-draft.md`): a per-frame framebuffer size
//! (256-640 by 1-512, in a max-size buffer), buttons past the 12-bit mask (L2, R2, L3, R3) and DualShock analog
//! axes. Nothing is frozen until it is agreed with the iOS app.
//! Never add frontend dependencies here: the crate must build for aarch64-apple-ios(-sim) and
//! aarch64-linux-android.

/// The CORE-ABI minor version the apps link today (v1.2); Fig's additions become v1.3.
pub const ABI_MINOR: u32 = 2;

/// The core's version string, for the apps' about screens.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The largest picture the core can hand over: 640x512 RGBA (VRAM height; see the v1.3 draft).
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
