//! Turns the raw byte stream into display lines (ASCII / UTF-8 / EUC-KR / HEX).
//! Decoding is streaming per direction, so a multi-byte character split across
//! two reads (e.g. "한" arriving as E1 | 95 9C) is still shown correctly.

use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Dir {
    Rx,
    Tx,
    Info,
    Error,
}

pub struct Entry {
    pub dir: Dir,
    pub time: DateTime<Local>,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum ViewMode {
    Ascii,
    Utf8,
    EucKr,
    Hex,
}

impl ViewMode {
    pub const ALL: [ViewMode; 4] = [ViewMode::Ascii, ViewMode::Utf8, ViewMode::EucKr, ViewMode::Hex];
    pub fn label(self) -> &'static str {
        match self {
            ViewMode::Ascii => "ASCII",
            ViewMode::Utf8 => "UTF-8",
            ViewMode::EucKr => "EUC-KR",
            ViewMode::Hex => "HEX",
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct ViewOpts {
    pub mode: ViewMode,
    pub show_tx: bool,
    pub gap_split: bool,
    pub gap_ms: u32,
    pub hex_per_line: usize,
}

impl Default for ViewOpts {
    fn default() -> Self {
        Self { mode: ViewMode::Utf8, show_tx: true, gap_split: true, gap_ms: 50, hex_per_line: 16 }
    }
}

pub struct Line {
    pub dir: Dir,
    pub ts: String,
    pub text: String,
    /// ASCII column in HEX mode
    pub side: String,
    nbytes: usize,
}

struct DirState {
    pending: Vec<u8>,
    last_cr: bool,
    euc: encoding_rs::Decoder,
}

impl DirState {
    fn new() -> Self {
        Self { pending: Vec::new(), last_cr: false, euc: encoding_rs::EUC_KR.new_decoder_without_bom_handling() }
    }
}

const MAX_LINES: usize = 200_000;
const MAX_LINE_CHARS: usize = 4000;

pub struct Renderer {
    pub lines: VecDeque<Line>,
    pub opts: ViewOpts,
    open: bool,
    last_dir: Option<Dir>,
    last_time: Option<DateTime<Local>>,
    rx: DirState,
    tx: DirState,
}

impl Renderer {
    pub fn new(opts: ViewOpts) -> Self {
        Self {
            lines: VecDeque::new(),
            opts,
            open: false,
            last_dir: None,
            last_time: None,
            rx: DirState::new(),
            tx: DirState::new(),
        }
    }

    pub fn clear(&mut self) {
        let opts = self.opts.clone();
        *self = Renderer::new(opts);
    }

    pub fn rebuild<'a>(&mut self, entries: impl Iterator<Item = &'a Entry>) {
        self.clear();
        for e in entries {
            self.feed(e);
        }
    }

    fn state(&mut self, dir: Dir) -> &mut DirState {
        if dir == Dir::Tx {
            &mut self.tx
        } else {
            &mut self.rx
        }
    }

    fn new_line(&mut self, dir: Dir, time: &DateTime<Local>) {
        if self.lines.len() >= MAX_LINES {
            self.lines.pop_front();
        }
        self.lines.push_back(Line {
            dir,
            ts: time.format("%H:%M:%S%.3f").to_string(),
            text: String::new(),
            side: String::new(),
            nbytes: 0,
        });
        self.open = true;
    }

    fn cur(&mut self, dir: Dir, time: &DateTime<Local>) -> &mut Line {
        if !self.open {
            self.new_line(dir, time);
        }
        self.lines.back_mut().unwrap()
    }

    fn break_line(&mut self, dir: Dir, time: &DateTime<Local>) {
        if self.open {
            self.open = false;
        } else {
            // an empty line (e.g. "\n\n")
            self.new_line(dir, time);
            self.open = false;
        }
    }

    pub fn feed(&mut self, e: &Entry) {
        match e.dir {
            Dir::Info | Dir::Error => {
                self.new_line(e.dir, &e.time);
                self.lines.back_mut().unwrap().text = String::from_utf8_lossy(&e.bytes).into_owned();
                self.open = false;
                self.last_dir = Some(e.dir);
                return;
            }
            Dir::Tx if !self.opts.show_tx => return,
            _ => {}
        }
        let gap = self.opts.gap_split
            && self
                .last_time
                .map_or(false, |t| (e.time - t).num_milliseconds() >= self.opts.gap_ms as i64);
        if self.last_dir != Some(e.dir) || gap {
            self.open = false;
        }
        self.last_dir = Some(e.dir);
        self.last_time = Some(e.time);

        match self.opts.mode {
            ViewMode::Hex => {
                let per = self.opts.hex_per_line.clamp(4, 64);
                for &b in &e.bytes {
                    let l = self.cur(e.dir, &e.time);
                    if l.nbytes > 0 {
                        l.text.push(' ');
                    }
                    l.text.push_str(&format!("{b:02X}"));
                    l.side.push(if (0x20..0x7F).contains(&b) { b as char } else { '.' });
                    l.nbytes += 1;
                    if l.nbytes >= per {
                        self.open = false;
                    }
                }
            }
            ViewMode::Ascii => {
                for &b in &e.bytes {
                    match b {
                        b'\r' | b'\n' | b'\t' | 0x20..=0x7E => self.put_char(e, b as char),
                        _ => self.put_raw(e, b),
                    }
                }
            }
            ViewMode::Utf8 => {
                let mut buf = std::mem::take(&mut self.state(e.dir).pending);
                buf.extend_from_slice(&e.bytes);
                let mut i = 0;
                loop {
                    match std::str::from_utf8(&buf[i..]) {
                        Ok(s) => {
                            for c in s.chars() {
                                self.put_char(e, c);
                            }
                            break;
                        }
                        Err(err) => {
                            let v = err.valid_up_to();
                            let s = std::str::from_utf8(&buf[i..i + v]).unwrap();
                            for c in s.chars() {
                                self.put_char(e, c);
                            }
                            i += v;
                            match err.error_len() {
                                Some(n) => {
                                    for k in 0..n {
                                        let b = buf[i + k];
                                        self.put_raw(e, b);
                                    }
                                    i += n;
                                }
                                None => {
                                    // incomplete character at the end: keep it for the next read
                                    self.state(e.dir).pending = buf[i..].to_vec();
                                    break;
                                }
                            }
                        }
                    }
                }
            }
            ViewMode::EucKr => {
                let st = self.state(e.dir);
                let cap = st.euc.max_utf8_buffer_length(e.bytes.len()).unwrap_or(e.bytes.len() * 3 + 16);
                let mut out = String::with_capacity(cap);
                let _ = st.euc.decode_to_string(&e.bytes, &mut out, false);
                for c in out.chars() {
                    self.put_char(e, c);
                }
            }
        }
    }

    fn put_raw(&mut self, e: &Entry, b: u8) {
        self.state(e.dir).last_cr = false;
        let l = self.cur(e.dir, &e.time);
        l.text.push_str(&format!("<{b:02X}>"));
    }

    fn put_char(&mut self, e: &Entry, c: char) {
        match c {
            '\r' => {
                self.state(e.dir).last_cr = true;
                self.break_line(e.dir, &e.time);
            }
            '\n' => {
                let st = self.state(e.dir);
                if st.last_cr {
                    st.last_cr = false;
                } else {
                    self.break_line(e.dir, &e.time);
                }
            }
            _ => {
                self.state(e.dir).last_cr = false;
                let l = self.cur(e.dir, &e.time);
                if c == '\t' {
                    l.text.push_str("    ");
                } else if c.is_control() {
                    l.text.push_str(&format!("<{:02X}>", c as u32));
                } else {
                    l.text.push(c);
                }
                if l.text.len() > MAX_LINE_CHARS {
                    self.open = false;
                }
            }
        }
    }

    pub fn line_tag(dir: Dir) -> &'static str {
        match dir {
            Dir::Rx => "RX",
            Dir::Tx => "TX",
            Dir::Info => "--",
            Dir::Error => "!!",
        }
    }

    /// Plain text of one line for copy/save.
    pub fn line_text(&self, l: &Line, show_time: bool, show_tag: bool) -> String {
        let mut s = String::new();
        if show_time {
            s.push_str(&l.ts);
            s.push(' ');
        }
        if show_tag {
            s.push_str(Self::line_tag(l.dir));
            s.push_str("  ");
        }
        if self.opts.mode == ViewMode::Hex && matches!(l.dir, Dir::Rx | Dir::Tx) {
            let w = self.opts.hex_per_line.clamp(4, 64) * 3 - 1;
            s.push_str(&format!("{:<w$}   {}", l.text, l.side, w = w));
        } else {
            s.push_str(&l.text);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ent(dir: Dir, b: &[u8]) -> Entry {
        Entry { dir, time: Local::now(), bytes: b.to_vec() }
    }
    #[test]
    fn utf8_split_across_reads() {
        let mut r = Renderer::new(ViewOpts { gap_split: false, ..Default::default() });
        let s = "안녕 abc\r\n".as_bytes();
        // feed one byte at a time
        for b in s {
            r.feed(&ent(Dir::Rx, &[*b]));
        }
        assert_eq!(r.lines.len(), 1);
        assert_eq!(r.lines[0].text, "안녕 abc");
    }
    #[test]
    fn euckr_split() {
        let mut r = Renderer::new(ViewOpts { mode: ViewMode::EucKr, gap_split: false, ..Default::default() });
        r.feed(&ent(Dir::Rx, &[0xC7]));
        r.feed(&ent(Dir::Rx, &[0xD1, b'A']));
        assert_eq!(r.lines[0].text, "한A");
    }
    #[test]
    fn hex_lines() {
        let mut r = Renderer::new(ViewOpts { mode: ViewMode::Hex, gap_split: false, ..Default::default() });
        r.feed(&ent(Dir::Rx, &(0u8..20).collect::<Vec<_>>()));
        assert_eq!(r.lines.len(), 2);
        assert_eq!(r.lines[1].text, "10 11 12 13");
    }
}
