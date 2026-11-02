//! Base64, once.
//!
//! There were five copies of `base64_encode` and five of `base64_decode` in
//! this crate: `commands/serve.rs`, `commands/transaction.rs`,
//! `network/https.rs`, `network/lit_protocol.rs`, `network/ssh.rs`. The five
//! encoders were behaviourally identical (four byte-identical, the fifth
//! differing only in variable names and a missing `with_capacity`).
//!
//! The decoders were not. Four of them validated. `transaction.rs`'s did not:
//!
//! ```text
//! _ => 0,                               // every unrecognized byte becomes zero
//! if chunk.len() < 4 { break; }          // a truncated tail is silently dropped
//! ```
//!
//! and its only return was `Ok(result)` -- a `Result` signature with no `Err`
//! anywhere in the body. That copy is the one the transaction write-ahead log
//! restores from, so a corrupted WAL payload decoded to *different bytes*,
//! `rollback` wrote those bytes over the file it was restoring, and counted it
//! as restored. A truncated payload -- which is the expected corruption, since
//! a crash mid-write is the event transactions exist for -- restored a
//! truncated file and also reported success.
//!
//! The sharpest part is at the call sites. `transaction.rs:186` and `:212`
//! each have a correct error arm:
//!
//! ```text
//! Err(e) => rollback_errors.push(format!("Failed to decode WAL for {}: {}", ...))
//! ```
//!
//! which could never run. The recovery path was written as though the decoder
//! validated, because the signature said it did. **A `Result` is a claim about
//! the body, and a caller cannot check it.** That is what makes this worse than
//! an ordinary missing check: the correct handling was already written.
//!
//! There were also no tests for base64 anywhere in the crate -- five copies of
//! a codec and nothing exercising any of them.

/// Encode `data` as standard base64 with `=` padding.
pub fn encode(data: &[u8]) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(CHARS[((triple >> 18) & 0x3F) as usize] as char);
        out.push(CHARS[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(CHARS[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(CHARS[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decode standard base64, rejecting anything that is not valid base64.
///
/// ASCII whitespace is skipped, since wrapped base64 is common in files and
/// headers, and because that is what the four validating copies did -- taking
/// the narrower CR/LF-only filter from the fifth would have rejected input the
/// network callers accept today.
///
/// Everything else outside the alphabet is an error, and so is a length that
/// is not a multiple of four -- a truncated payload is the one input a decoder
/// on a recovery path must never accept.
///
/// The error type is `String` so that all five callers can use this: the three
/// network modules return `String` already, and `LitError` has
/// `From<String>`, so `?` converts for the other two.
pub fn decode(input: &str) -> Result<Vec<u8>, String> {
    fn val(c: u8) -> Result<u32, String> {
        match c {
            b'A'..=b'Z' => Ok((c - b'A') as u32),
            b'a'..=b'z' => Ok((c - b'a' + 26) as u32),
            b'0'..=b'9' => Ok((c - b'0' + 52) as u32),
            b'+' => Ok(62),
            b'/' => Ok(63),
            b'=' => Ok(0),
            _ => Err(format!("Invalid base64 character: {}", c as char)),
        }
    }

    let bytes: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        if chunk.len() < 4 {
            return Err("Invalid base64 length".to_string());
        }
        let n = (val(chunk[0])? << 18)
            | (val(chunk[1])? << 12)
            | (val(chunk[2])? << 6)
            | val(chunk[3])?;
        out.push(((n >> 16) & 0xFF) as u8);
        if chunk[2] != b'=' {
            out.push(((n >> 8) & 0xFF) as u8);
        }
        if chunk[3] != b'=' {
            out.push((n & 0xFF) as u8);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_round_trips_every_length_up_to_a_few_blocks() {
        for len in 0..=32usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 7 + 13) as u8).collect();
            let encoded = encode(&data);
            assert_eq!(
                decode(&encoded).expect("our own output must decode"),
                data,
                "length {} did not survive the round trip (encoded {:?})",
                len,
                encoded
            );
        }
    }

    #[test]
    fn it_round_trips_every_byte_value() {
        let data: Vec<u8> = (0..=255u8).collect();
        assert_eq!(decode(&encode(&data)).unwrap(), data);
    }

    #[test]
    fn it_matches_known_vectors() {
        assert_eq!(encode(b""), "");
        assert_eq!(encode(b"f"), "Zg==");
        assert_eq!(encode(b"fo"), "Zm8=");
        assert_eq!(encode(b"foo"), "Zm9v");
        assert_eq!(encode(b"foob"), "Zm9vYg==");
        assert_eq!(encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(decode("Zm9vYmFy").unwrap(), b"foobar");
    }

    /// The defect in the `transaction.rs` copy: an unrecognized byte became
    /// zero, so corrupt input decoded to *different bytes* and returned `Ok`.
    #[test]
    fn an_invalid_character_is_rejected_not_absorbed() {
        let err = decode("Zm9v!mFy").expect_err("`!` is not base64");
        assert!(err.contains("Invalid base64 character"), "got {}", err);

        // The specific way it went wrong: returning `Ok` with other bytes.
        assert!(
            decode("Zm9v!mFy").is_err(),
            "corrupt input must not decode to anything at all"
        );
    }

    /// The other half: a truncated payload. This is the corruption a
    /// write-ahead log actually suffers, because a crash part-way through a
    /// write is the event it exists to recover from.
    #[test]
    fn a_truncated_payload_is_rejected_not_silently_shortened() {
        let full = encode(b"foobar");
        assert_eq!(full, "Zm9vYmFy");
        for cut in [1usize, 2, 3, 5, 6, 7] {
            let truncated = &full[..cut];
            let err = decode(truncated)
                .err()
                .unwrap_or_else(|| panic!("{:?} is not a whole number of blocks", truncated));
            assert!(err.contains("Invalid base64 length"), "got {}", err);
        }
    }

    #[test]
    fn wrapped_base64_still_decodes() {
        let data: Vec<u8> = (0..200u8).collect();
        let encoded = encode(&data);
        let wrapped: String = encoded
            .as_bytes()
            .chunks(64)
            .map(|c| format!("{}\r\n", std::str::from_utf8(c).unwrap()))
            .collect();
        assert_eq!(decode(&wrapped).unwrap(), data);
    }
}
