/// A key on the keyboard. Use [`crate::Desktop::type_text`] for text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Ctrl,
    Shift,
    Alt,
    /// The Windows, Command or Super key.
    Meta,
    Enter,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
    /// F1 to F12.
    Function(u8),
    /// A letter or digit, named by its place on a US keyboard.
    Character(char),
}

pub fn track(held: &mut Vec<u32>, code: u32, pressed: bool) {
    held.retain(|other| *other != code);
    if pressed {
        held.push(code);
    }
}

/// Key codes from the kernel's `input-event-codes.h`.
pub fn key_code(key: Key) -> Option<u32> {
    /// Finds `c` in a keyboard row whose codes run upwards from `first`.
    fn row(c: char, keys: &str, first: u32) -> Option<u32> {
        keys.chars()
            .zip(first..)
            .find_map(|(k, code)| (k == c).then_some(code))
    }
    Some(match key {
        Key::Escape => 1,
        Key::Backspace => 14,
        Key::Tab => 15,
        Key::Enter => 28,
        Key::Ctrl => 29,
        Key::Shift => 42,
        Key::Alt => 56,
        Key::Space => 57,
        Key::Home => 102,
        Key::Up => 103,
        Key::PageUp => 104,
        Key::Left => 105,
        Key::Right => 106,
        Key::End => 107,
        Key::Down => 108,
        Key::PageDown => 109,
        Key::Insert => 110,
        Key::Delete => 111,
        Key::Meta => 125,
        Key::Function(n @ 1..=10) => 58 + u32::from(n),
        Key::Function(n @ 11..=12) => 76 + u32::from(n),
        Key::Function(_) => return None,
        Key::Character(c) => {
            let c = c.to_ascii_lowercase();
            return row(c, "1234567890-=", 2)
                .or_else(|| row(c, "qwertyuiop[]", 16))
                .or_else(|| row(c, "asdfghjkl;'`", 30))
                .or_else(|| row(c, "\\zxcvbnm,./", 43));
        }
    })
}

/// Windows scan code for a code from [`key_code`], and whether it is one of the
/// "extended" keys. The kernel numbers the main block like a PC keyboard does.
#[cfg(any(windows, test))]
pub fn scan_code(code: u32) -> Option<(u16, bool)> {
    let extended = match code {
        1..=88 => return Some((code as u16, false)),
        102 => 0x47,
        103 => 0x48,
        104 => 0x49,
        105 => 0x4b,
        106 => 0x4d,
        107 => 0x4f,
        108 => 0x50,
        109 => 0x51,
        110 => 0x52,
        111 => 0x53,
        125 => 0x5b,
        _ => return None,
    };
    Some((extended, true))
}

/// macOS key code for a code from [`key_code`]. macOS numbers keys in its own
/// order. Insert is where Apple keyboards have Help.
#[cfg(any(target_os = "macos", test))]
pub fn mac_code(code: u32) -> Option<u16> {
    const MAIN: [u16; 58] = [
        // Escape, digits, Backspace.
        53, 18, 19, 20, 21, 23, 22, 26, 28, 25, 29, 27, 24, 51, //
        // Tab, QWERTY row, Enter, Ctrl.
        48, 12, 13, 14, 15, 17, 16, 32, 34, 31, 35, 33, 30, 36, 59, //
        // ASDF row, Shift.
        0, 1, 2, 3, 5, 4, 38, 40, 37, 41, 39, 50, 56, //
        // Backslash, ZXCV row, right Shift, keypad star, Alt, Space, Caps Lock.
        42, 6, 7, 8, 9, 11, 45, 46, 43, 47, 44, 60, 67, 58, 49, 57,
    ];
    const FUNCTION: [u16; 10] = [122, 120, 99, 118, 96, 97, 98, 100, 101, 109];
    const NAVIGATION: [u16; 10] = [115, 126, 116, 123, 124, 119, 125, 121, 114, 117];
    let find = |keys: &[u16], first| keys.get(code.checked_sub(first)? as usize).copied();
    match code {
        87 => Some(103),
        88 => Some(111),
        125 => Some(55),
        1..=58 => find(&MAIN, 1),
        59..=68 => find(&FUNCTION, 59),
        _ => find(&NAVIGATION, 102),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_codes_match_the_kernel() {
        for (key, code) in [
            (Key::Character('1'), 2),
            (Key::Character('0'), 11),
            (Key::Character('q'), 16),
            (Key::Character('A'), 30),
            (Key::Character('z'), 44),
            (Key::Character('/'), 53),
            (Key::Function(1), 59),
            (Key::Function(10), 68),
            (Key::Function(11), 87),
            (Key::Function(12), 88),
        ] {
            assert_eq!(key_code(key), Some(code), "{key:?}");
        }
        assert_eq!(key_code(Key::Character('é')), None);
        assert_eq!(key_code(Key::Function(13)), None);
    }

    #[test]
    fn held_keys_are_tracked_once() {
        let mut held = Vec::new();
        for (code, pressed) in [(29, true), (46, true), (29, true), (46, false)] {
            track(&mut held, code, pressed);
        }
        assert_eq!(held, [29]);
    }

    #[test]
    fn scan_codes_match_a_pc_keyboard() {
        for (key, scan) in [
            (Key::Escape, (0x01, false)),
            (Key::Enter, (0x1c, false)),
            (Key::Character('a'), (0x1e, false)),
            (Key::Function(12), (0x58, false)),
            (Key::Up, (0x48, true)),
            (Key::Delete, (0x53, true)),
            (Key::Meta, (0x5b, true)),
        ] {
            assert_eq!(key_code(key).and_then(scan_code), Some(scan), "{key:?}");
        }
        assert_eq!(scan_code(99), None);
    }

    #[test]
    fn mac_codes_match_an_apple_keyboard() {
        for (key, mac) in [
            (Key::Escape, 53),
            (Key::Character('1'), 18),
            (Key::Character('0'), 29),
            (Key::Backspace, 51),
            (Key::Tab, 48),
            (Key::Character('q'), 12),
            (Key::Enter, 36),
            (Key::Ctrl, 59),
            (Key::Character('a'), 0),
            (Key::Character('`'), 50),
            (Key::Shift, 56),
            (Key::Character('z'), 6),
            (Key::Character('/'), 44),
            (Key::Alt, 58),
            (Key::Space, 49),
            (Key::Function(1), 122),
            (Key::Function(10), 109),
            (Key::Function(12), 111),
            (Key::Home, 115),
            (Key::Down, 125),
            (Key::Delete, 117),
            (Key::Meta, 55),
        ] {
            assert_eq!(key_code(key).and_then(mac_code), Some(mac), "{key:?}");
        }
        assert_eq!(mac_code(0), None);
        assert_eq!(mac_code(112), None);
    }
}
