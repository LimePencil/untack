//! One-pass ST_Xstring decoding. Original spellings are retained by callers.
//! See MS-OI29500 22.9.2.19; escaped underscores must not be decoded twice.

use std::borrow::Cow;

pub(crate) fn decode(text: &str) -> Cow<'_, str> {
    if text.contains("_x") {
        Cow::Owned(decode_with_status(text).0)
    } else {
        Cow::Borrowed(text)
    }
}

pub(crate) fn decoded_if_complete(text: &str) -> Option<String> {
    if !text.contains("_x") || !crate::xml::has_ooxml_escape(text) {
        return None;
    }
    let (decoded, complete) = decode_with_status(text);
    (complete && decoded != text).then_some(decoded)
}

/// The flag is false if a potential escape remains uninterpreted in the source.
/// Inspect source tokens, not decoded output: an escaped underscore can produce
/// a deliberately literal escape spelling which must never be decoded again.
pub(crate) fn decode_with_status(text: &str) -> (String, bool) {
    fn unit(bytes: &[u8]) -> Option<u16> {
        if bytes.len() < 7 || bytes[0] != b'_' || bytes[1] != b'x' || bytes[6] != b'_' {
            return None;
        }
        bytes[2..6].iter().try_fold(0u16, |value, b| {
            (*b as char)
                .to_digit(16)
                .map(|digit| value * 16 + digit as u16)
        })
    }
    let mut result = String::with_capacity(text.len());
    let mut complete = true;
    let mut offset = 0;
    while offset < text.len() {
        let rest = &text[offset..];
        if let Some(first) = unit(rest.as_bytes()) {
            if (0xD800..=0xDBFF).contains(&first) {
                if let Some(second) = unit(&rest.as_bytes()[7..]) {
                    if (0xDC00..=0xDFFF).contains(&second) {
                        let scalar =
                            0x10000 + ((first as u32 - 0xD800) << 10) + second as u32 - 0xDC00;
                        result.push(char::from_u32(scalar).unwrap());
                        offset += 14;
                        continue;
                    }
                }
            } else if let Some(ch) = char::from_u32(first as u32) {
                result.push(ch);
                offset += 7;
                continue;
            }
            // Unpaired surrogates have no Rust/JSON Unicode scalar equivalent.
            // Preserve their spelling rather than inserting a replacement character.
            complete = false;
        } else if rest.as_bytes().get(1) == Some(&b'X')
            && rest.as_bytes().get(6) == Some(&b'_')
            && rest.starts_with('_')
            && rest.as_bytes()[2..6].iter().all(u8::is_ascii_hexdigit)
        {
            complete = false;
        }
        let ch = rest.chars().next().unwrap();
        result.push(ch);
        offset += ch.len_utf8();
    }
    (result, complete)
}

#[cfg(test)]
mod tests {
    use super::decode;
    #[test]
    fn escapes_are_single_pass_and_unicode_safe() {
        assert_eq!(decode("한_x000D_글_xD83D__xDE00_"), "한\r글😀");
        assert_eq!(decode("_x005F_x0041_"), "_x0041_");
        assert_eq!(decode("_x005f__x0041_"), "_A");
        assert_eq!(decode("_x0000_"), "\0");
        for literal in [
            "_xD800_",
            "_xDC00_",
            "_xD800__x0041",
            "_X0041_",
            "_xZZZZ_",
            "_x004",
        ] {
            assert_eq!(decode(literal), literal);
        }
    }
}
