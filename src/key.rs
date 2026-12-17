use crate::term::{ReadByte, Terminal};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Ctrl(u8),
    Meta(char),
    Paste(String),
    Esc,
    Enter,
    Tab,
    BackTab,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F(u8),
    ScrollUp(usize, usize),
    ScrollDown(usize, usize),
    MouseClick {
        row: usize,
        col: usize,
        shift: bool,
        ctrl: bool,
    },
    MouseIgnore,
    Resize,
    Timeout,
    Unknown,
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first < 0xE0 {
        2
    } else if first < 0xF0 {
        3
    } else {
        4
    }
}

fn parse_sgr_mouse(body: &str, final_byte: u8) -> Key {
    let mut parts = body.split(';');
    if let (Some(btn), Some(col), Some(row)) = (
        parts.next().and_then(|s| s.parse::<u16>().ok()),
        parts.next().and_then(|s| s.parse::<usize>().ok()),
        parts.next().and_then(|s| s.parse::<usize>().ok()),
    ) {
        if final_byte == b'M' {
            let r = row.saturating_sub(1);
            let c = col.saturating_sub(1);
            let base = btn & !0x1C; // strip Shift(4), Meta(8), Ctrl(16)
            return match base {
                0 => Key::MouseClick {
                    row: r,
                    col: c,
                    shift: (btn & 4) != 0,
                    ctrl: (btn & 16) != 0,
                },
                64 => Key::ScrollUp(r, c),
                65 => Key::ScrollDown(r, c),
                _ => Key::MouseIgnore,
            };
        }
    }
    Key::MouseIgnore
}

fn parse_csi(term: &Terminal) -> Key {
    let mut seq = [0u8; 32];
    let mut len = 0;

    while len < seq.len() {
        match term.read_continuation(25) {
            ReadByte::Byte(b) => {
                seq[len] = b;
                len += 1;
                if (0x40..=0x7E).contains(&b) {
                    break;
                }
            }
            _ => break,
        }
    }

    if len >= 6 && seq[0] == b'<' && matches!(seq[len - 1], b'M' | b'm') {
        if let Ok(body) = std::str::from_utf8(&seq[1..len - 1]) {
            return parse_sgr_mouse(body, seq[len - 1]);
        }
        return Key::MouseIgnore;
    }

    match &seq[..len] {
        b"A" => Key::Up,
        b"B" => Key::Down,
        b"C" => Key::Right,
        b"D" => Key::Left,
        b"H" | b"1~" | b"7~" => Key::Home,
        b"F" | b"4~" | b"8~" => Key::End,
        b"3~" => Key::Delete,
        b"5~" => Key::PageUp,
        b"6~" => Key::PageDown,
        b"Z" | b"9;2u" => Key::BackTab,
        b"11~" => Key::F(1),
        b"12~" => Key::F(2),
        b"13~" => Key::F(3),
        b"14~" => Key::F(4),
        b"15~" => Key::F(5),
        b"17~" => Key::F(6),
        b"18~" => Key::F(7),
        b"19~" => Key::F(8),
        b"200~" => Key::Paste(read_bracketed_paste(term)),
        _ => Key::Unknown,
    }
}

fn read_bracketed_paste(term: &Terminal) -> String {
    const END_SEQ: &[u8] = b"\x1b[201~";
    let mut raw = Vec::new();
    while let ReadByte::Byte(b) = term.read_continuation(-1) {
        raw.push(b);
        if raw.ends_with(END_SEQ) {
            raw.truncate(raw.len() - END_SEQ.len());
            break;
        }
    }
    String::from_utf8_lossy(&raw)
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

fn parse_ss3(term: &Terminal) -> Key {
    match term.read_continuation(25) {
        ReadByte::Byte(b'H') => Key::Home,
        ReadByte::Byte(b'F') => Key::End,
        ReadByte::Byte(b'A') => Key::Up,
        ReadByte::Byte(b'B') => Key::Down,
        ReadByte::Byte(b'C') => Key::Right,
        ReadByte::Byte(b'D') => Key::Left,
        ReadByte::Byte(b'P') => Key::F(1),
        ReadByte::Byte(b'Q') => Key::F(2),
        ReadByte::Byte(b'R') => Key::F(3),
        ReadByte::Byte(b'S') => Key::F(4),
        _ => Key::Unknown,
    }
}

fn parse_escape(term: &Terminal) -> Key {
    match term.read_continuation(50) {
        ReadByte::Timeout => Key::Esc,
        ReadByte::Resized => Key::Resize,
        ReadByte::Eof => Key::Esc,
        ReadByte::Byte(b'[') => parse_csi(term),
        ReadByte::Byte(b'O') => parse_ss3(term),
        ReadByte::Byte(0x1B) => Key::Esc,
        ReadByte::Byte(b) => Key::Meta(b as char),
    }
}

pub fn read_key_timeout(term: &Terminal, timeout_ms: i32) -> Option<Key> {
    match term.read_byte(timeout_ms) {
        ReadByte::Eof => None,
        ReadByte::Timeout => Some(Key::Timeout),
        ReadByte::Resized => Some(Key::Resize),
        ReadByte::Byte(b) => Some(match b {
            0x00 => Key::Ctrl(b' '),
            0x08 | 0x7F => Key::Backspace,
            0x09 => Key::Tab,
            0x0A | 0x0D => Key::Enter,
            0x1B => parse_escape(term),
            0x1F => Key::Ctrl(b'_'),
            1..=26 => Key::Ctrl(b'a' + b - 1),
            0x20..=0x7E => Key::Char(b as char),
            0x80..=0xFF => {
                let need = utf8_len(b);
                let mut buf = [0u8; 4];
                buf[0] = b;
                let mut got = 1;
                while got < need {
                    if let ReadByte::Byte(nb) = term.read_continuation(20) {
                        buf[got] = nb;
                        got += 1;
                    } else {
                        break;
                    }
                }
                std::str::from_utf8(&buf[..got])
                    .ok()
                    .and_then(|s| s.chars().next())
                    .map(Key::Char)
                    .unwrap_or(Key::Unknown)
            }
            _ => Key::Unknown,
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sgr_mouse_parses_clicks_and_modifiers() {
        assert_eq!(
            parse_sgr_mouse("0;10;5", b'M'),
            Key::MouseClick {
                row: 4,
                col: 9,
                shift: false,
                ctrl: false
            }
        );
        assert_eq!(
            parse_sgr_mouse("16;3;2", b'M'),
            Key::MouseClick {
                row: 1,
                col: 2,
                shift: false,
                ctrl: true
            }
        );
        assert_eq!(
            parse_sgr_mouse("4;3;2", b'M'),
            Key::MouseClick {
                row: 1,
                col: 2,
                shift: true,
                ctrl: false
            }
        );
        assert_eq!(parse_sgr_mouse("64;10;5", b'M'), Key::ScrollUp(4, 9));
        assert_eq!(parse_sgr_mouse("65;10;5", b'M'), Key::ScrollDown(4, 9));
        assert_eq!(parse_sgr_mouse("0;10;5", b'm'), Key::MouseIgnore);
    }
}
