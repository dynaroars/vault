use std::io::{self, Write};
use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicBool, Ordering};

static RESIZED: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigwinch(_: libc::c_int) {
    RESIZED.store(true, Ordering::SeqCst);
}

pub enum ReadByte {
    Byte(u8),
    Timeout,
    Resized,
    Eof,
}

pub struct Terminal {
    orig: libc::termios,
    raw: libc::termios,
    pub light_bg: bool,
}

impl Terminal {
    pub fn new() -> io::Result<Self> {
        unsafe {
            libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        }
        let mut orig = MaybeUninit::<libc::termios>::uninit();
        if unsafe { libc::tcgetattr(libc::STDIN_FILENO, orig.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let orig = unsafe { orig.assume_init() };
        let mut raw = orig;
        unsafe { libc::cfmakeraw(&mut raw) };

        if unsafe { libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw) } != 0 {
            return Err(io::Error::last_os_error());
        }

        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = handle_sigwinch as *const () as usize;
            sa.sa_flags = 0; // no SA_RESTART so poll() wakes on SIGWINCH
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(libc::SIGWINCH, &sa, std::ptr::null_mut());
        }

        let mut term = Self {
            orig,
            raw,
            light_bg: false,
        };
        term.light_bg = term.detect_light_bg();
        term.enter_tui();
        Ok(term)
    }

    pub fn enter_tui(&self) {
        self.write_str("\x1b[?1049h\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[?25l\x1b[2J\x1b[H");
    }

    pub fn leave_tui(&self) {
        self.write_str("\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[?25h\x1b[0m\x1b[?1049l");
    }

    pub fn suspend(&self) {
        self.leave_tui();
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.orig);
        }
    }

    pub fn resume(&self) {
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.raw);
        }
        self.enter_tui();
    }

    fn detect_light_bg(&self) -> bool {
        self.write_str("\x1b]11;?\x07");
        let mut resp = Vec::with_capacity(64);
        for _ in 0..64 {
            match self.read_byte(30) {
                ReadByte::Byte(b) => {
                    resp.push(b);
                    if b == 0x07 || resp.ends_with(b"\x1b\\") {
                        break;
                    }
                }
                _ => break,
            }
        }
        if let Ok(s) = std::str::from_utf8(&resp) {
            if let Some(is_light) = parse_osc11_light(s) {
                return is_light;
            }
        }
        if let Ok(fgbg) = std::env::var("COLORFGBG") {
            if let Some(bg) = fgbg.rsplit(';').next().and_then(|v| v.parse::<u8>().ok()) {
                return bg >= 7;
            }
        }
        false
    }

    pub fn size(&self) -> (usize, usize) {
        let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
        let ok = unsafe { libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) } == 0;
        let rows = if ok && ws.ws_row > 4 {
            ws.ws_row as usize
        } else {
            24
        };
        let cols = if ok && ws.ws_col > 10 {
            ws.ws_col as usize
        } else {
            80
        };
        (rows, cols)
    }

    pub fn take_resized(&self) -> bool {
        RESIZED.swap(false, Ordering::SeqCst)
    }

    pub fn read_byte(&self, timeout_ms: i32) -> ReadByte {
        self.read_input(timeout_ms, true)
    }

    // A resize must not split a UTF-8 character, escape sequence or paste.
    pub fn read_continuation(&self, timeout_ms: i32) -> ReadByte {
        self.read_input(timeout_ms, false)
    }

    fn read_input(&self, timeout_ms: i32, report_resize: bool) -> ReadByte {
        loop {
            if report_resize && self.take_resized() {
                return ReadByte::Resized;
            }
            let mut pfd = libc::pollfd {
                fd: libc::STDIN_FILENO,
                events: libc::POLLIN,
                revents: 0,
            };
            let ret = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
            if ret < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    if report_resize && self.take_resized() {
                        return ReadByte::Resized;
                    }
                    continue;
                }
                return ReadByte::Eof;
            }
            if ret == 0 {
                return ReadByte::Timeout;
            }
            let mut b: u8 = 0;
            let n = unsafe { libc::read(libc::STDIN_FILENO, &mut b as *mut u8 as *mut _, 1) };
            if n < 0 && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if n <= 0 {
                return ReadByte::Eof;
            }
            return ReadByte::Byte(b);
        }
    }

    pub fn write_str(&self, s: &str) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(s.as_bytes());
        let _ = out.flush();
    }
}

impl Drop for Terminal {
    fn drop(&mut self) {
        self.leave_tui();
        unsafe {
            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.orig);
        }
    }
}

fn parse_osc11_light(resp: &str) -> Option<bool> {
    let value = resp.strip_prefix("\x1b]11;rgb:")?;
    let rgb = value
        .strip_suffix('\x07')
        .or_else(|| value.strip_suffix("\x1b\\"))?;
    let mut parts = rgb.split('/');
    let parse_ch = |s: &str| -> Option<u32> {
        if !(1..=4).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let value = u32::from_str_radix(s, 16).ok()?;
        Some(value * 255 / ((1 << (4 * s.len())) - 1))
    };
    let r = parse_ch(parts.next()?)?;
    let g = parse_ch(parts.next()?)?;
    let b = parse_ch(parts.next()?)?;
    parts
        .next()
        .is_none()
        .then_some(299 * r + 587 * g + 114 * b > 128_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn osc11_detects_light_and_dark_backgrounds() {
        assert_eq!(
            parse_osc11_light("\x1b]11;rgb:ffff/ffff/ffff\x07"),
            Some(true)
        );
        assert_eq!(
            parse_osc11_light("\x1b]11;rgb:1e1e/1e1e/2e2e\x1b\\"),
            Some(false)
        );
        assert_eq!(parse_osc11_light("\x1b]11;rgb:f/fff/ff\x07"), Some(true));
        assert_eq!(parse_osc11_light("\x1b]10;rgb:ff/ff/ff\x07"), None);
        assert_eq!(parse_osc11_light("\x1b]11;rgb:ff/ff/ff/ff\x07"), None);
        assert_eq!(parse_osc11_light("garbage"), None);
    }
}
