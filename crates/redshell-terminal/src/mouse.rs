//! Mouse reporting (xterm conventions): which events a program asked for
//! and how to encode them.

use alacritty_terminal::term::TermMode;

use crate::input::KeyMods;

/// Mouse buttons in a [`MouseReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// No button held: plain motion.
    None,
}

/// What happened in a [`MouseReport`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    /// The mouse moved to another cell (with `button` held, if any).
    Motion,
}

/// One mouse event at a 0-based viewport cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseReport {
    pub button: MouseButton,
    pub action: MouseAction,
    pub col: usize,
    pub row: usize,
    pub mods: KeyMods,
}

/// Which events the program wants: DECSET 1000, 1002 or 1003.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseTracking {
    /// Presses and releases.
    Click,
    /// Also motion while a button is held.
    Drag,
    /// Also motion with no button held.
    Motion,
}

/// How reports are encoded: the default `CSI M` bytes, UTF-8 coordinates
/// (DECSET 1005) or SGR (DECSET 1006).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseEncoding {
    Normal,
    Utf8,
    Sgr,
}

/// The mouse reporting a program has enabled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseProtocol {
    pub tracking: MouseTracking,
    pub encoding: MouseEncoding,
}

impl MouseProtocol {
    /// The protocol enabled in `mode`, or `None` when the mouse is not tracked.
    pub fn from_mode(mode: TermMode) -> Option<Self> {
        let tracking = if mode.contains(TermMode::MOUSE_MOTION) {
            MouseTracking::Motion
        } else if mode.contains(TermMode::MOUSE_DRAG) {
            MouseTracking::Drag
        } else if mode.contains(TermMode::MOUSE_REPORT_CLICK) {
            MouseTracking::Click
        } else {
            return None;
        };
        let encoding = if mode.contains(TermMode::SGR_MOUSE) {
            MouseEncoding::Sgr
        } else if mode.contains(TermMode::UTF8_MOUSE) {
            MouseEncoding::Utf8
        } else {
            MouseEncoding::Normal
        };
        Some(Self { tracking, encoding })
    }

    /// The bytes for `report`, or `None` when the program did not ask for
    /// this kind of motion or the cell is beyond what the encoding can carry.
    pub fn encode(self, report: &MouseReport) -> Option<Vec<u8>> {
        let motion = report.action == MouseAction::Motion;
        if motion && !self.wants_motion(report.button != MouseButton::None) {
            return None;
        }
        let mut code: u8 = match report.button {
            MouseButton::Left => 0,
            MouseButton::Middle => 1,
            MouseButton::Right => 2,
            MouseButton::None => 3,
            MouseButton::WheelUp => 64,
            MouseButton::WheelDown => 65,
        };
        code += 4 * report.mods.shift as u8 + 8 * report.mods.alt as u8 + 16 * report.mods.ctrl as u8;
        if motion {
            code += 32;
        }
        let release = report.action == MouseAction::Release;
        if self.encoding == MouseEncoding::Sgr {
            let suffix = if release { 'm' } else { 'M' };
            return Some(format!("\x1b[<{code};{};{}{suffix}", report.col + 1, report.row + 1).into_bytes());
        }
        // The legacy encodings cannot say which button was released.
        if release {
            code |= 3;
        }
        let mut out = vec![0x1b, b'[', b'M', 32 + code];
        self.push_coord(&mut out, report.col)?;
        self.push_coord(&mut out, report.row)?;
        Some(out)
    }

    fn wants_motion(self, button_held: bool) -> bool {
        match self.tracking {
            MouseTracking::Click => false,
            MouseTracking::Drag => button_held,
            MouseTracking::Motion => true,
        }
    }

    /// Appends a legacy coordinate: one byte (up to 223), or a UTF-8
    /// character (up to 2015) in UTF-8 mode.
    fn push_coord(self, out: &mut Vec<u8>, pos: usize) -> Option<()> {
        let value = u32::try_from(pos).ok()? + 33;
        if self.encoding == MouseEncoding::Utf8 {
            let c = char::from_u32(value).filter(|_| value < 0x800)?;
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            out.push(u8::try_from(value).ok()?);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_MODS: KeyMods = KeyMods { ctrl: false, alt: false, shift: false };

    fn report(button: MouseButton, action: MouseAction, col: usize, row: usize) -> MouseReport {
        MouseReport { button, action, col, row, mods: NO_MODS }
    }

    fn protocol(tracking: MouseTracking, encoding: MouseEncoding) -> MouseProtocol {
        MouseProtocol { tracking, encoding }
    }

    #[test]
    fn mode_picks_the_widest_tracking() {
        // Claude Code enables 1000, 1002, 1003 and 1006 together.
        let all = TermMode::MOUSE_REPORT_CLICK | TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION | TermMode::SGR_MOUSE;
        assert_eq!(MouseProtocol::from_mode(all), Some(protocol(MouseTracking::Motion, MouseEncoding::Sgr)));
        let drag = TermMode::MOUSE_DRAG | TermMode::UTF8_MOUSE;
        assert_eq!(MouseProtocol::from_mode(drag), Some(protocol(MouseTracking::Drag, MouseEncoding::Utf8)));
        let click = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(MouseProtocol::from_mode(click), Some(protocol(MouseTracking::Click, MouseEncoding::Normal)));
        assert_eq!(MouseProtocol::from_mode(TermMode::SGR_MOUSE), None);
    }

    #[test]
    fn sgr_reports() {
        let p = protocol(MouseTracking::Motion, MouseEncoding::Sgr);
        let enc = |r: MouseReport| p.encode(&r).map(String::from_utf8).unwrap().unwrap();
        assert_eq!(enc(report(MouseButton::Left, MouseAction::Press, 0, 0)), "\x1b[<0;1;1M");
        assert_eq!(enc(report(MouseButton::Left, MouseAction::Motion, 4, 2)), "\x1b[<32;5;3M");
        assert_eq!(enc(report(MouseButton::None, MouseAction::Motion, 4, 2)), "\x1b[<35;5;3M");
        assert_eq!(enc(report(MouseButton::Left, MouseAction::Release, 1, 1)), "\x1b[<0;2;2m");
        assert_eq!(enc(report(MouseButton::WheelDown, MouseAction::Press, 4, 2)), "\x1b[<65;5;3M");
        let ctrl = MouseReport {
            mods: KeyMods { ctrl: true, ..NO_MODS },
            ..report(MouseButton::Left, MouseAction::Press, 0, 0)
        };
        assert_eq!(enc(ctrl), "\x1b[<16;1;1M");
    }

    #[test]
    fn legacy_reports() {
        let p = protocol(MouseTracking::Drag, MouseEncoding::Normal);
        assert_eq!(p.encode(&report(MouseButton::Left, MouseAction::Press, 0, 0)).unwrap(), b"\x1b[M !!");
        assert_eq!(p.encode(&report(MouseButton::Left, MouseAction::Motion, 1, 2)).unwrap(), b"\x1b[M@\"#");
        assert_eq!(p.encode(&report(MouseButton::Left, MouseAction::Release, 0, 0)).unwrap(), b"\x1b[M#!!");
        assert_eq!(p.encode(&report(MouseButton::Left, MouseAction::Press, 222, 0)).unwrap(), b"\x1b[M \xff!");
        assert_eq!(p.encode(&report(MouseButton::Left, MouseAction::Press, 223, 0)), None);

        let utf8 = protocol(MouseTracking::Click, MouseEncoding::Utf8);
        assert_eq!(
            utf8.encode(&report(MouseButton::Left, MouseAction::Press, 300, 0)).unwrap(),
            "\x1b[M \u{14d}!".as_bytes()
        );
    }

    #[derive(Default)]
    struct Sent(parking_lot::Mutex<Vec<u8>>);

    impl crate::ExternalIo for Sent {
        fn write(&self, bytes: &[u8]) {
            self.0.lock().extend_from_slice(bytes);
        }
    }

    #[test]
    fn reports_leave_the_selection_alone() {
        let sent = std::sync::Arc::new(Sent::default());
        let (t, _feed) = crate::Terminal::external(crate::TerminalOptions::default(), sent.clone()).unwrap();
        t.feed(b"\x1b[?1003h\x1b[?1006hselected");
        t.start_selection(0, 0, false, 1);
        t.update_selection(0, 7, true);
        t.report_mouse(report(MouseButton::None, MouseAction::Motion, 2, 3));
        assert_eq!(sent.0.lock().as_slice(), b"\x1b[<35;3;4M");
        assert_eq!(t.selection_text().as_deref(), Some("selected"));
    }

    #[test]
    fn motion_only_when_asked_for() {
        let moved = |tracking, button| {
            protocol(tracking, MouseEncoding::Sgr).encode(&report(button, MouseAction::Motion, 0, 0)).is_some()
        };
        assert!(!moved(MouseTracking::Click, MouseButton::Left));
        assert!(moved(MouseTracking::Drag, MouseButton::Left));
        assert!(!moved(MouseTracking::Drag, MouseButton::None));
        assert!(moved(MouseTracking::Motion, MouseButton::None));
    }
}
