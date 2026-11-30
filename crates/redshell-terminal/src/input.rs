//! Keyboard → byte sequence encoding (xterm conventions).
//!
//! UI-toolkit agnostic: the UI translates its key event into a key name plus
//! [`KeyMods`] and asks [`encode_key`] for the bytes to send to the PTY.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyMods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeyMods {
    /// xterm modifier parameter (1 + shift + 2·alt + 4·ctrl).
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.ctrl || self.alt || self.shift
    }
}

/// Terminal modes that change how keys are encoded.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputModes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub bracketed_paste: bool,
}

/// Encodes a key press. `key` uses lower-case names (`"enter"`, `"up"`,
/// `"f5"`, `"a"`); `text` is the produced character, if any.
pub fn encode_key(key: &str, text: Option<&str>, mods: KeyMods, modes: InputModes) -> Option<Vec<u8>> {
    let csi_mod = |final_byte: char| -> Vec<u8> {
        if mods.any() {
            format!("\x1b[1;{}{}", mods.param(), final_byte).into_bytes()
        } else if modes.app_cursor {
            format!("\x1bO{final_byte}").into_bytes()
        } else {
            format!("\x1b[{final_byte}").into_bytes()
        }
    };
    let tilde = |code: u8| -> Vec<u8> {
        if mods.any() {
            format!("\x1b[{code};{}~", mods.param()).into_bytes()
        } else {
            format!("\x1b[{code}~").into_bytes()
        }
    };
    let alt_prefix = |mut bytes: Vec<u8>| {
        if mods.alt {
            bytes.insert(0, 0x1b);
        }
        bytes
    };

    let bytes = match key {
        "enter" => alt_prefix(vec![b'\r']),
        "tab" if mods.shift => b"\x1b[Z".to_vec(),
        "tab" => alt_prefix(vec![b'\t']),
        "backspace" if mods.ctrl => alt_prefix(vec![0x08]),
        "backspace" => alt_prefix(vec![0x7f]),
        "escape" => alt_prefix(vec![0x1b]),
        "space" if mods.ctrl => vec![0x00],
        "up" => csi_mod('A'),
        "down" => csi_mod('B'),
        "right" => csi_mod('C'),
        "left" => csi_mod('D'),
        "home" => csi_mod('H'),
        "end" => csi_mod('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" | "f2" | "f3" | "f4" => {
            let final_byte = (b'P' + (key.as_bytes()[1] - b'1')) as char;
            if mods.any() {
                format!("\x1b[1;{}{final_byte}", mods.param()).into_bytes()
            } else {
                format!("\x1bO{final_byte}").into_bytes()
            }
        }
        _ if key.starts_with('f') && key.len() <= 3 && key[1..].parse::<u8>().is_ok() => {
            let n: u8 = key[1..].parse().ok()?;
            let code = match n {
                5 => 15,
                6 => 17,
                7 => 18,
                8 => 19,
                9 => 20,
                10 => 21,
                11 => 23,
                12 => 24,
                _ => return None,
            };
            tilde(code)
        }
        _ => {
            // Printable / control characters.
            if mods.ctrl {
                let ch = key.chars().next()?;
                if key.chars().count() == 1 {
                    let ctrl = match ch.to_ascii_lowercase() {
                        c @ 'a'..='z' => Some(c as u8 - b'a' + 1),
                        '@' | '2' => Some(0),
                        '[' | '3' => Some(0x1b),
                        '\\' | '4' => Some(0x1c),
                        ']' | '5' => Some(0x1d),
                        '^' | '6' => Some(0x1e),
                        '_' | '-' | '7' => Some(0x1f),
                        '?' | '8' => Some(0x7f),
                        _ => None,
                    };
                    if let Some(c) = ctrl {
                        return Some(alt_prefix(vec![c]));
                    }
                }
            }
            let text = text.filter(|t| !t.is_empty())?;
            alt_prefix(text.as_bytes().to_vec())
        }
    };
    Some(bytes)
}

/// Wraps pasted text for the shell, honouring bracketed-paste mode and
/// normalising newlines to carriage returns.
pub fn encode_paste(text: &str, modes: InputModes) -> Vec<u8> {
    let normalised = text.replace("\r\n", "\r").replace('\n', "\r");
    if modes.bracketed_paste {
        // Strip any embedded end marker so pasted text can't break out.
        let safe = normalised.replace("\x1b[201~", "");
        format!("\x1b[200~{safe}\x1b[201~").into_bytes()
    } else {
        normalised.into_bytes()
    }
}

/// Mouse buttons for [`encode_mouse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion with no button (or with the button held, see `pressed`).
    None,
}

/// SGR (1006) mouse report. `col`/`row` are 0-based cells.
pub fn encode_mouse(
    button: MouseButton,
    col: usize,
    row: usize,
    pressed: bool,
    motion: bool,
    mods: KeyMods,
) -> Vec<u8> {
    let mut code: u32 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    if mods.shift {
        code += 4;
    }
    if mods.alt {
        code += 8;
    }
    if mods.ctrl {
        code += 16;
    }
    if motion {
        code += 32;
    }
    let suffix = if pressed { 'M' } else { 'm' };
    format!("\x1b[<{code};{};{}{suffix}", col + 1, row + 1).into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: KeyMods = KeyMods { ctrl: false, alt: false, shift: false };

    #[test]
    fn basics() {
        let m = InputModes::default();
        assert_eq!(encode_key("enter", None, NONE, m).unwrap(), b"\r");
        assert_eq!(encode_key("a", Some("a"), NONE, m).unwrap(), b"a");
        assert_eq!(encode_key("c", Some("c"), KeyMods { ctrl: true, ..NONE }, m).unwrap(), [3]);
        assert_eq!(encode_key("b", Some("b"), KeyMods { alt: true, ..NONE }, m).unwrap(), b"\x1bb");
    }

    #[test]
    fn cursor_modes() {
        let app = InputModes { app_cursor: true, ..Default::default() };
        assert_eq!(encode_key("up", None, NONE, InputModes::default()).unwrap(), b"\x1b[A");
        assert_eq!(encode_key("up", None, NONE, app).unwrap(), b"\x1bOA");
        assert_eq!(encode_key("left", None, KeyMods { ctrl: true, ..NONE }, app).unwrap(), b"\x1b[1;5D");
    }

    #[test]
    fn function_keys() {
        let m = InputModes::default();
        assert_eq!(encode_key("f1", None, NONE, m).unwrap(), b"\x1bOP");
        assert_eq!(encode_key("f5", None, NONE, m).unwrap(), b"\x1b[15~");
        assert_eq!(encode_key("delete", None, KeyMods { shift: true, ..NONE }, m).unwrap(), b"\x1b[3;2~");
    }

    #[test]
    fn mouse() {
        assert_eq!(encode_mouse(MouseButton::Left, 0, 0, true, false, NONE), b"\x1b[<0;1;1M");
        assert_eq!(encode_mouse(MouseButton::WheelDown, 4, 2, true, false, NONE), b"\x1b[<65;5;3M");
        assert_eq!(encode_mouse(MouseButton::Left, 1, 1, false, false, NONE), b"\x1b[<0;2;2m");
    }

    #[test]
    fn paste() {
        let bp = InputModes { bracketed_paste: true, ..Default::default() };
        assert_eq!(encode_paste("a\nb", InputModes::default()), b"a\rb");
        assert_eq!(encode_paste("x", bp), b"\x1b[200~x\x1b[201~");
    }
}
