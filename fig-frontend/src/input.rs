//! Keyboard (minifb) and gamepad (gilrs) -> pad 1's button mask; the gamepads themselves are
//! `basket_app::pads` (one port, `Ports::Assigned`).
//!
//! [`PSX_BUTTONS`] describes the sixteen buttons to the generic input code in the controller's
//! own bit order (`Psx::set_buttons`, `fig_core::sio::Pad`: SELECT L3 R3 START UP RIGHT DOWN LEFT
//! L2 R2 L1 R1 TRIANGLE CIRCLE CROSS SQUARE, bit 0 to 15). The live layouts are
//! `ui::input::KeyMap` and `ui::input::PadMap`; the tables here are their defaults. L3 and R3 are
//! the analog pad's stick clicks: the digital pad Fig plugs in has none, but they keep a binding
//! so the mask stays whole (CORE-ABI v1.3).

use crate::ui::input::{ButtonSet, KeyMap, MenuRoles, PadMap};
use basket_app::pads::{STICK_DEADZONE, stick_to_dpad};
use gilrs::Button;
use minifb::Key;

pub const SELECT: u16 = 1 << 0;
pub const L3: u16 = 1 << 1;
pub const R3: u16 = 1 << 2;
pub const START: u16 = 1 << 3;
pub const UP: u16 = 1 << 4;
pub const RIGHT: u16 = 1 << 5;
pub const DOWN: u16 = 1 << 6;
pub const LEFT: u16 = 1 << 7;
pub const L2: u16 = 1 << 8;
pub const R2: u16 = 1 << 9;
pub const L1: u16 = 1 << 10;
pub const R1: u16 = 1 << 11;
pub const TRIANGLE: u16 = 1 << 12;
pub const CIRCLE: u16 = 1 << 13;
pub const CROSS: u16 = 1 << 14;
pub const SQUARE: u16 = 1 << 15;

/// Every button bit.
pub const ALL: u16 = 0xFFFF;

/// The names fig-test's input scripts use (`fig_test::button_bit`), in bit order.
pub const NAMES: [&str; 16] =
    ["SELECT", "L3", "R3", "START", "UP", "RIGHT", "DOWN", "LEFT", "L2", "R2", "L1", "R1", "TRIANGLE", "CIRCLE", "CROSS", "SQUARE"];

/// The console's buttons, ordered as the mask's bits, and the ones the menus use: CROSS confirms
/// (the American convention), CIRCLE backs out, L1 and R1 turn pages, START starts.
pub const PSX_BUTTONS: ButtonSet = ButtonSet {
    names: &NAMES,
    bits: &[SELECT, L3, R3, START, UP, RIGHT, DOWN, LEFT, L2, R2, L1, R1, TRIANGLE, CIRCLE, CROSS, SQUARE],
    roles: MenuRoles {
        up: UP,
        down: DOWN,
        left: LEFT,
        right: RIGHT,
        confirm: CROSS,
        back: CIRCLE,
        prev_page: L1,
        next_page: R1,
        start: START,
    },
};

/// The button bit of a button name, as the generic code wants it.
pub fn bit(name: &str) -> u16 {
    NAMES.iter().position(|n| n.eq_ignore_ascii_case(name)).map(|i| PSX_BUTTONS.bits[i]).unwrap_or(0)
}

pub fn default_keymap() -> KeyMap {
    KeyMap::new(PSX_BUTTONS, KEYBOARD_MAP)
}

pub fn default_padmap() -> PadMap {
    PadMap::new(PSX_BUTTONS, GAMEPAD_MAP)
}

/// Default keyboard layout, the face buttons by position as on the other fruits: X = CROSS
/// (confirm, where the Fruit Basket's A sits), Z = CIRCLE (back), S = TRIANGLE, A = SQUARE;
/// Q / W = L1 / R1, 1 / 3 = L2 / R2, E / R = L3 / R3; Right Shift = SELECT, Enter = START;
/// arrows.
pub const KEYBOARD_MAP: &[(Key, u16)] = &[
    (Key::RightShift, SELECT),
    (Key::E, L3),
    (Key::R, R3),
    (Key::Enter, START),
    (Key::Up, UP),
    (Key::Right, RIGHT),
    (Key::Down, DOWN),
    (Key::Left, LEFT),
    (Key::Key1, L2),
    (Key::Key3, R2),
    (Key::Q, L1),
    (Key::W, R1),
    (Key::S, TRIANGLE),
    (Key::Z, CIRCLE),
    (Key::X, CROSS),
    (Key::A, SQUARE),
];

/// Default gamepad layout by face position (the PlayStation's own: CROSS at the bottom, CIRCLE
/// on the right, TRIANGLE at the top, SQUARE on the left), L1/R1 on the bumpers, L2/R2 on the
/// triggers, L3/R3 on the stick clicks.
pub const GAMEPAD_MAP: &[(Button, u16)] = &[
    (Button::Select, SELECT),
    (Button::LeftThumb, L3),
    (Button::RightThumb, R3),
    (Button::Start, START),
    (Button::DPadUp, UP),
    (Button::DPadRight, RIGHT),
    (Button::DPadDown, DOWN),
    (Button::DPadLeft, LEFT),
    (Button::LeftTrigger2, L2),
    (Button::RightTrigger2, R2),
    (Button::LeftTrigger, L1),
    (Button::RightTrigger, R1),
    (Button::North, TRIANGLE),
    (Button::East, CIRCLE),
    (Button::South, CROSS),
    (Button::West, SQUARE),
];

/// How long SELECT+START must be held to open the pause menu from a pad.
pub const PAD_PAUSE_HOLD: std::time::Duration = std::time::Duration::from_secs(1);

/// The controller route to the pause menu (the Fruit Basket couch convention): the Guide button,
/// or SELECT+START held for [`PAD_PAUSE_HOLD`]. The hold fires once; both buttons must be
/// released before it can fire again. The game still sees them.
#[derive(Debug, Default)]
pub struct PadPause {
    held_since: Option<std::time::Instant>,
    fired: bool,
}

impl PadPause {
    /// `pad_pressed`: pad buttons that went down this frame; `mask`: the buttons held now. True
    /// when the pause menu should toggle.
    pub fn update(&mut self, pad_pressed: &[Button], mask: u16, now: std::time::Instant) -> bool {
        let combo = SELECT | START;
        let mut toggle = pad_pressed.contains(&Button::Mode);
        if mask & combo == combo {
            let since = *self.held_since.get_or_insert(now);
            if !self.fired && now.duration_since(since) >= PAD_PAUSE_HOLD {
                self.fired = true;
                toggle = true;
            }
        } else {
            self.held_since = None;
            self.fired = false;
        }
        toggle
    }
}

/// The game's mask for a DualShock in analog mode: basket-app folds the left stick into the
/// D-pad bits (the menus and the digital pad want that), but in analog mode the stick is its own
/// input, so the arrows it would press are taken out. An arrow held on the D-pad in the same
/// direction as the stick goes with them. Digital mode keeps the mask as it is.
pub fn analog_mask(mask: u16, axes: [i16; 4], analog: bool) -> u16 {
    if !analog {
        return mask;
    }
    // back to gilrs's convention (+y up) for the fold
    let (x, y) = (axes[0] as f32 / 32767.0, -(axes[1] as f32) / 32767.0);
    mask & !stick_to_dpad(x, y, STICK_DEADZONE, &PSX_BUTTONS.roles)
}

/// Drop simultaneous opposite directions (possible when keyboard and pad disagree); the
/// console's pad cannot report them and some games misbehave.
pub fn sanitize(mask: u16) -> u16 {
    let mut m = mask & ALL;
    if m & (LEFT | RIGHT) == (LEFT | RIGHT) {
        m &= !(LEFT | RIGHT);
    }
    if m & (UP | DOWN) == (UP | DOWN) {
        m &= !(UP | DOWN);
    }
    m
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROLES: &MenuRoles = &PSX_BUTTONS.roles;

    #[test]
    fn pad_pause_is_guide_or_a_one_second_select_start_hold() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        let at = |ms: u64| t0 + Duration::from_millis(ms);
        let combo = SELECT | START;
        let mut p = PadPause::default();
        assert!(p.update(&[Button::Mode], 0, at(0)), "Guide toggles at once");
        assert!(!p.update(&[], 0, at(16)));
        assert!(!p.update(&[], combo, at(100)));
        assert!(!p.update(&[], combo | CROSS, at(1099)));
        assert!(p.update(&[], combo, at(1100)), "a 1 s hold fires");
        assert!(!p.update(&[], combo, at(3000)), "once per hold");
        assert!(!p.update(&[], START, at(3016)));
        assert!(!p.update(&[], combo, at(3600)));
        assert!(p.update(&[], combo, at(4600)), "release, then hold again");
    }

    #[test]
    fn the_set_is_the_controllers_bit_order() {
        assert_eq!(PSX_BUTTONS.names.len(), PSX_BUTTONS.bits.len());
        for (n, b) in PSX_BUTTONS.names.iter().zip(PSX_BUTTONS.bits) {
            assert_eq!(bit(n), *b, "{n}");
            assert_eq!(fig_test::button_bit(n), Some(*b), "{n}: as fig-test's input scripts name it");
        }
        assert!(PSX_BUTTONS.bits.iter().enumerate().all(|(i, b)| *b == 1 << i), "the mask's bit order");
        assert_eq!(PSX_BUTTONS.bits.iter().fold(0, |m, b| m | b), ALL);
        assert_eq!(bit("nonsense"), 0);
    }

    #[test]
    fn default_maps_match_the_tables_and_never_take_a_hotkey() {
        let m = default_keymap();
        for (k, b) in [
            (Key::X, CROSS),
            (Key::Z, CIRCLE),
            (Key::S, TRIANGLE),
            (Key::A, SQUARE),
            (Key::Q, L1),
            (Key::W, R1),
            (Key::Key1, L2),
            (Key::Key3, R2),
            (Key::RightShift, SELECT),
            (Key::Enter, START),
        ] {
            assert_eq!(m.key_for(b), k);
        }
        assert_eq!(m.mask(|k| matches!(k, Key::X | Key::Left)), CROSS | LEFT);
        for k in &m.keys {
            assert!(!crate::debug_ui::HOTKEYS.iter().any(|(h, _)| h == k), "{k:?} is a hotkey");
        }
        let p = default_padmap();
        assert_eq!(
            (p.button_for(CROSS), p.button_for(CIRCLE), p.button_for(TRIANGLE), p.button_for(SQUARE)),
            (Button::South, Button::East, Button::North, Button::West)
        );
        assert_eq!(p.mask(|b| matches!(b, Button::South | Button::DPadLeft)), CROSS | LEFT);
        // the menus: CROSS confirms, CIRCLE backs out, L1/R1 page, START starts
        let acts = crate::ui::input::actions(&m, &[Key::X, Key::Z, Key::Q, Key::W, Key::Enter], &[Key::Up], 0, 0);
        use crate::ui::input::Action::*;
        assert_eq!(acts, vec![Up, Confirm, Back, PrevPage, NextPage, Start]);
    }

    #[test]
    fn stick_mapping() {
        assert_eq!(stick_to_dpad(0.0, 0.0, 0.5, ROLES), 0);
        assert_eq!(stick_to_dpad(1.0, 0.0, 0.5, ROLES), RIGHT);
        assert_eq!(stick_to_dpad(-0.6, 0.9, 0.5, ROLES), LEFT | UP);
        assert_eq!(stick_to_dpad(0.0, -1.0, 0.5, ROLES), DOWN);
    }

    #[test]
    fn analog_mode_takes_the_sticks_arrows_out() {
        let held = LEFT | CROSS;
        assert_eq!(analog_mask(held, [-30000, 0, 0, 0], false), held, "digital mode: the fold stays");
        assert_eq!(analog_mask(held, [-30000, 0, 0, 0], true), CROSS, "analog mode: the stick's LEFT goes");
        assert_eq!(analog_mask(UP | CROSS, [0, -30000, 0, 0], true), CROSS, "stick up (Y negative) was UP");
        assert_eq!(analog_mask(held, [0, 0, -30000, 0], true), held, "the right stick never folds");
        assert_eq!(analog_mask(held, [-1000, 0, 0, 0], true), held, "inside the deadzone the arrow is the D-pad's");
    }

    #[test]
    fn sanitize_opposites() {
        assert_eq!(sanitize(LEFT | RIGHT | CROSS), CROSS);
        assert_eq!(sanitize(UP | DOWN | LEFT), LEFT);
        assert_eq!(sanitize(0xFFFF), ALL & !(LEFT | RIGHT | UP | DOWN));
    }
}
