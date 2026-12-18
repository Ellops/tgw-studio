//! Lowercase hex for keys and digests.

use std::fmt::Write as _;

use thiserror::Error;

/// Text that is not the expected hex.
#[derive(Debug, Clone, Copy, Error, PartialEq, Eq)]
pub enum HexError {
    /// Wrong number of hex digits.
    #[error("expected {expected} hex digits, got {actual}")]
    Length {
        /// Digits needed.
        expected: usize,
        /// Digits given.
        actual: usize,
    },
    /// A character that is not a hex digit.
    #[error("not a hex digit: {0:?}")]
    Digit(char),
}

/// Encodes bytes as lowercase hex.
#[must_use]
pub fn encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Decodes exactly `N` bytes of hex, either case, ignoring surrounding whitespace.
pub fn decode<const N: usize>(text: &str) -> Result<[u8; N], HexError> {
    let text = text.trim();
    if text.len() != N * 2 {
        return Err(HexError::Length {
            expected: N * 2,
            actual: text.chars().count(),
        });
    }
    let mut out = [0u8; N];
    let mut digits = text.chars();
    for byte in &mut out {
        let mut value = 0u8;
        for _ in 0..2 {
            let c = digits.next().unwrap_or_default();
            let digit = c.to_digit(16).ok_or(HexError::Digit(c))?;
            value = (value << 4) | u8::try_from(digit).unwrap_or_default();
        }
        *byte = value;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips() {
        let bytes = [0x00, 0x7f, 0xab, 0xff];
        assert_eq!(encode(&bytes), "007fabff");
        assert_eq!(decode::<4>("007FABff\n"), Ok(bytes));
    }

    #[test]
    fn refuses_bad_text() {
        assert_eq!(
            decode::<2>("abc"),
            Err(HexError::Length {
                expected: 4,
                actual: 3
            })
        );
        assert_eq!(decode::<2>("ab+1"), Err(HexError::Digit('+')));
        assert_eq!(decode::<1>("é"), Err(HexError::Digit('é')));
    }
}
