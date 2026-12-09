//! Turning what the user typed into bytes (HEX / text with escapes / encodings).

use crate::lang::tr;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum SendMode {
    Text,
    Hex,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum LineEnd {
    None,
    Cr,
    Lf,
    CrLf,
}

impl LineEnd {
    pub const ALL: [LineEnd; 4] = [LineEnd::None, LineEnd::Cr, LineEnd::Lf, LineEnd::CrLf];
    pub fn label(self) -> &'static str {
        match self {
            LineEnd::None => tr("없음", "None"),
            LineEnd::Cr => "CR (\\r)",
            LineEnd::Lf => "LF (\\n)",
            LineEnd::CrLf => "CR+LF",
        }
    }
    pub fn bytes(self) -> &'static [u8] {
        match self {
            LineEnd::None => b"",
            LineEnd::Cr => b"\r",
            LineEnd::Lf => b"\n",
            LineEnd::CrLf => b"\r\n",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum TextEnc {
    Utf8,
    EucKr,
}

impl TextEnc {
    pub fn label(self) -> &'static str {
        match self {
            TextEnc::Utf8 => "UTF-8",
            TextEnc::EucKr => "EUC-KR (CP949)",
        }
    }
}

pub fn encode_text(s: &str, enc: TextEnc) -> Vec<u8> {
    match enc {
        TextEnc::Utf8 => s.as_bytes().to_vec(),
        TextEnc::EucKr => encoding_rs::EUC_KR.encode(s).0.into_owned(),
    }
}

/// Parse "01 02 0A", "01020A", "0x01,0x02", "01-02:0A" …
pub fn parse_hex(input: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    for tok in input.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | ':' | '-')) {
        if tok.is_empty() {
            continue;
        }
        let t = tok
            .strip_prefix("0x")
            .or_else(|| tok.strip_prefix("0X"))
            .or_else(|| tok.strip_prefix('$'))
            .unwrap_or(tok);
        if t.is_empty() {
            return Err(format!("'{tok}' {}", tr("은(는) 올바른 HEX 값이 아닙니다", "is not a valid HEX value")));
        }
        if let Some(bad) = t.chars().find(|c| !c.is_ascii_hexdigit()) {
            return Err(format!("{} '{bad}'", tr("HEX에 쓸 수 없는 문자", "Invalid HEX character")));
        }
        if t.len() == 1 {
            out.push(u8::from_str_radix(t, 16).unwrap());
        } else if t.len() % 2 == 0 {
            for i in (0..t.len()).step_by(2) {
                out.push(u8::from_str_radix(&t[i..i + 2], 16).unwrap());
            }
        } else {
            return Err(format!("'{tok}' {}", tr("자릿수가 홀수입니다 (2자리씩 입력)", "has an odd number of digits (use 2 per byte)")));
        }
    }
    Ok(out)
}

/// Text with escapes: \r \n \t \0 \\ \xHH. Literal text is encoded with `enc`.
pub fn parse_text(input: &str, escapes: bool, enc: TextEnc) -> Result<Vec<u8>, String> {
    if !escapes {
        return Ok(encode_text(input, enc));
    }
    let mut out = Vec::new();
    let mut lit = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            lit.push(c);
            continue;
        }
        let Some(n) = chars.next() else {
            lit.push('\\');
            break;
        };
        let raw: Option<u8> = match n {
            'r' => Some(b'\r'),
            'n' => Some(b'\n'),
            't' => Some(b'\t'),
            '0' => Some(0),
            'e' => Some(0x1B),
            '\\' => {
                lit.push('\\');
                None
            }
            'x' | 'X' => {
                let mut h = String::new();
                for _ in 0..2 {
                    match chars.peek() {
                        Some(d) if d.is_ascii_hexdigit() => {
                            h.push(*d);
                            chars.next();
                        }
                        _ => break,
                    }
                }
                if h.is_empty() {
                    return Err(tr("\\x 뒤에는 HEX 숫자가 와야 합니다 (예: \\x1B)", "\\x must be followed by HEX digits (e.g. \\x1B)").into());
                }
                Some(u8::from_str_radix(&h, 16).unwrap())
            }
            other => {
                lit.push('\\');
                lit.push(other);
                None
            }
        };
        if let Some(b) = raw {
            out.extend(encode_text(&lit, enc));
            lit.clear();
            out.push(b);
        }
    }
    out.extend(encode_text(&lit, enc));
    Ok(out)
}

pub fn build_payload(
    input: &str,
    mode: SendMode,
    escapes: bool,
    enc: TextEnc,
    line_end: LineEnd,
) -> Result<Vec<u8>, String> {
    match mode {
        SendMode::Hex => parse_hex(input),
        SendMode::Text => {
            let mut v = parse_text(input, escapes, enc)?;
            v.extend_from_slice(line_end.bytes());
            Ok(v)
        }
    }
}

pub fn hex_preview(bytes: &[u8], max: usize) -> String {
    let mut s = String::new();
    for (i, b) in bytes.iter().take(max).enumerate() {
        if i > 0 {
            s.push(' ');
        }
        s.push_str(&format!("{b:02X}"));
    }
    if bytes.len() > max {
        s.push_str(" …");
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex() {
        assert_eq!(parse_hex("01 02 0a").unwrap(), vec![1, 2, 10]);
        assert_eq!(parse_hex("0x01,0xFF").unwrap(), vec![1, 255]);
        assert_eq!(parse_hex("A1B2").unwrap(), vec![0xA1, 0xB2]);
        assert!(parse_hex("ABC").is_err());
        assert!(parse_hex("zz").is_err());
    }
    #[test]
    fn text() {
        assert_eq!(parse_text("A\\r\\n", true, TextEnc::Utf8).unwrap(), b"A\r\n");
        assert_eq!(parse_text("\\x1B[", true, TextEnc::Utf8).unwrap(), b"\x1B[");
        assert_eq!(parse_text("한", true, TextEnc::EucKr).unwrap(), vec![0xC7, 0xD1]);
    }
}
