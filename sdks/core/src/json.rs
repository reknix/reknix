//! Just enough JSON writing for event bodies.

use std::io::Write;

use crate::Value;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// A string of at most `max` characters. NUL characters are removed, because the
/// server cannot store them.
pub fn string(out: &mut Vec<u8>, text: &str, max: usize) {
    out.push(b'"');
    let bytes = text.as_bytes();
    let (mut from, mut at, mut chars) = (0, 0, 0);
    while at < bytes.len() {
        let byte = bytes[at];
        // Every byte except a continuation byte starts a character.
        if byte & 0xC0 != 0x80 {
            if chars == max {
                break;
            }
            chars += 1;
        }
        if byte < 0x20 || byte == b'"' || byte == b'\\' {
            out.extend_from_slice(&bytes[from..at]);
            from = at + 1;
            match byte {
                0 => chars -= 1,
                b'\n' => out.extend_from_slice(b"\\n"),
                b'\r' => out.extend_from_slice(b"\\r"),
                b'\t' => out.extend_from_slice(b"\\t"),
                b'"' | b'\\' => out.extend_from_slice(&[b'\\', byte]),
                _ => out.extend_from_slice(&[
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    HEX[usize::from(byte >> 4)],
                    HEX[usize::from(byte & 15)],
                ]),
            }
        }
        at += 1;
    }
    out.extend_from_slice(&bytes[from..at]);
    out.push(b'"');
}

pub fn value(out: &mut Vec<u8>, value: Value, max_text: usize) {
    // Writing to a Vec cannot fail.
    let _ = match value {
        Value::Int(number) => write!(out, "{number}"),
        // `Debug` is valid JSON for every finite number, also very large ones.
        Value::Float(number) if number.is_finite() => write!(out, "{number:?}"),
        Value::Float(_) => out.write_all(b"null"),
        Value::Bool(yes) => write!(out, "{yes}"),
        Value::Str(text) => {
            string(out, text, max_text);
            Ok(())
        }
    };
}

pub fn hex(out: &mut Vec<u8>, id: &[u8; 16]) {
    for &byte in id {
        out.push(HEX[usize::from(byte >> 4)]);
        out.push(HEX[usize::from(byte & 15)]);
    }
}

/// `2026-01-31T23:59:59Z`, from seconds since 1970 (not negative).
pub fn utc(out: &mut Vec<u8>, unix: f64) {
    let seconds = unix as u64;
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    // Days to a calendar date, after Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    // Written by hand: this runs for every event.
    let mut text = *b"0000-00-00T00:00:00Z";
    for (at, number) in [
        (0, year / 100),
        (2, year % 100),
        (5, month),
        (8, day),
        (11, rest / 3600),
        (14, rest / 60 % 60),
        (17, rest % 60),
    ] {
        text[at] = b'0' + (number / 10 % 10) as u8;
        text[at + 1] = b'0' + (number % 10) as u8;
    }
    out.extend_from_slice(&text);
}
