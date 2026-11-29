//! Modified UTF-7 for IMAP mailbox names (RFC 3501, section 5.1.3).
//!
//! Servers transmit non-ASCII mailbox names like `Gel&APY-schte Elemente`;
//! users and agents type `Gelöschte Elemente`. Everything inside imapx works
//! with the decoded form, the transport encodes on the way out.

/// base64 alphabet used by modified UTF-7 (`/` is replaced by `,`).
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+,";

/// Encode a mailbox name for the wire.
pub fn encode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut pending: Vec<u8> = Vec::new();

    for character in name.chars() {
        if character == '&' {
            flush(&mut pending, &mut out);
            out.push_str("&-");
        } else if is_direct(character) {
            flush(&mut pending, &mut out);
            out.push(character);
        } else {
            let mut buffer = [0u16; 2];
            for unit in character.encode_utf16(&mut buffer) {
                pending.extend_from_slice(&unit.to_be_bytes());
            }
        }
    }
    flush(&mut pending, &mut out);
    out
}

/// Decode a wire mailbox name into UTF-8.
pub fn decode(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut characters = name.chars().peekable();

    while let Some(character) = characters.next() {
        if character != '&' {
            out.push(character);
            continue;
        }
        if characters.peek() == Some(&'-') {
            characters.next();
            out.push('&');
            continue;
        }
        let mut encoded = String::new();
        for next in characters.by_ref() {
            if next == '-' {
                break;
            }
            encoded.push(next);
        }
        out.push_str(&decode_utf16(&encoded));
    }
    out
}

/// True for ASCII that may appear unencoded.
fn is_direct(character: char) -> bool {
    ('\u{20}'..='\u{7e}').contains(&character) && character != '&'
}

fn flush(pending: &mut Vec<u8>, out: &mut String) {
    if pending.is_empty() {
        return;
    }
    out.push('&');
    out.push_str(&encode_base64(pending));
    out.push('-');
    pending.clear();
}

fn encode_base64(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(ALPHABET[(triple >> 18) as usize & 0x3f] as char);
        out.push(ALPHABET[(triple >> 12) as usize & 0x3f] as char);
        if chunk.len() > 1 {
            out.push(ALPHABET[(triple >> 6) as usize & 0x3f] as char);
        }
        if chunk.len() > 2 {
            out.push(ALPHABET[triple as usize & 0x3f] as char);
        }
    }
    out
}

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits = 0u32;
    for character in text.chars() {
        let value = ALPHABET
            .iter()
            .position(|candidate| *candidate as char == character)? as u32;
        buffer = (buffer << 6) | value;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buffer >> bits) as u8);
        }
    }
    Some(out)
}

fn decode_utf16(encoded: &str) -> String {
    let Some(bytes) = decode_base64(encoded) else {
        // Not valid modified UTF-7: keep the original text visible.
        return format!("&{encoded}-");
    };
    let (pairs, _) = bytes.as_chunks::<2>();
    let units: Vec<u16> = pairs.iter().map(|pair| u16::from_be_bytes(*pair)).collect();
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_is_unchanged() {
        assert_eq!(encode("INBOX"), "INBOX");
        assert_eq!(decode("INBOX"), "INBOX");
        assert_eq!(encode("Archiv/2026"), "Archiv/2026");
    }

    #[test]
    fn encodes_umlauts_like_the_server() {
        assert_eq!(encode("Entwürfe"), "Entw&APw-rfe");
        assert_eq!(encode("Gelöschte Elemente"), "Gel&APY-schte Elemente");
    }

    #[test]
    fn decodes_server_names() {
        assert_eq!(decode("Entw&APw-rfe"), "Entwürfe");
        assert_eq!(decode("Gel&APY-schte Elemente"), "Gelöschte Elemente");
    }

    #[test]
    fn ampersand_round_trip() {
        assert_eq!(encode("A&B"), "A&-B");
        assert_eq!(decode("A&-B"), "A&B");
        assert_eq!(encode("A&APw-B"), "A&-APw-B");
        assert_eq!(decode(&encode("A&APw-B")), "A&APw-B");
    }

    #[test]
    fn round_trip_for_cjk_and_emoji() {
        for name in ["日本語", "INBOX/Ünïcödé", "🎉 Party", "a b c", "Ä"] {
            assert_eq!(decode(&encode(name)), name, "round trip failed for {name}");
        }
    }

    #[test]
    fn broken_encoding_is_kept_visible() {
        assert_eq!(decode("bad&!!!-name"), "bad&!!!-name");
        assert_eq!(decode("trailing&APw"), "trailingü");
    }

    #[test]
    fn base64_helpers_round_trip() {
        for input in [&b"a"[..], b"ab", b"abc", b"abcd", b"hello world!"] {
            let encoded = encode_base64(input);
            assert_eq!(decode_base64(&encoded).expect("decode").as_slice(), input);
        }
    }
}
