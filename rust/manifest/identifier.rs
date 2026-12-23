//! NIP-5A named site identifiers and gateway hostnames.

use anyhow::{Context, Result, bail, ensure};
use rustic_applesauce::helpers::{AddressPointer, naddr_encode};

use super::NAMED_KIND;

const PUBKEY_BYTES: usize = 32;
const PUBKEY_DIGITS: usize = 50;
const MAX_ID_LENGTH: usize = 13;

/// Append one digit in `input_base` to a big-endian number in `output_base`.
/// Both bases are at most 256, so every intermediate result fits in a u16.
fn append_digit(number: &mut [u8], digit: u8, input_base: u16, output_base: u16) -> u16 {
    let mut carry = u16::from(digit);
    for place in number.iter_mut().rev() {
        carry += u16::from(*place) * input_base;
        *place = (carry % output_base) as u8;
        carry /= output_base;
    }
    carry
}

/// Encode a hex public key as the fixed-width prefix of a named site hostname.
pub fn encode_pubkey_base36(pubkey: &str) -> Result<String> {
    let bytes = hex::decode(pubkey)?;
    ensure!(
        bytes.len() == PUBKEY_BYTES,
        "Expected 32-byte pubkey, got {} bytes",
        bytes.len()
    );
    // 36^50 > 256^32, so every public key fits.
    let mut digits = [0; PUBKEY_DIGITS];
    for byte in bytes {
        append_digit(&mut digits, byte, 256, 36);
    }
    Ok(digits
        .into_iter()
        .map(|digit| b"0123456789abcdefghijklmnopqrstuvwxyz"[digit as usize] as char)
        .collect())
}

/// Decode the lowercase base36 hostname prefix, rejecting values over 256 bits.
pub fn decode_pubkey_base36(input: &str) -> Result<String> {
    let length = input.encode_utf16().count();
    ensure!(
        length == PUBKEY_DIGITS,
        "Expected 50-character base36 string, got {length} characters"
    );
    let mut bytes = [0; PUBKEY_BYTES];
    for c in input.chars() {
        let digit = match c {
            '0'..='9' => c as u8 - b'0',
            'a'..='z' => c as u8 - b'a' + 10,
            _ => bail!("Invalid base36 character: '{c}'"),
        };
        ensure!(
            append_digit(&mut bytes, digit, 36, 256) == 0,
            "Base36 value does not fit into 32-byte pubkey"
        );
    }
    Ok(hex::encode(bytes))
}

/// Format a NIP-19 named site address without relay hints.
pub fn naddr(pubkey: &str, site_id: &str) -> Result<String> {
    naddr_encode(&AddressPointer {
        kind: NAMED_KIND.into(),
        pubkey: pubkey.into(),
        identifier: site_id.into(),
        relays: vec![],
    })
    .context("Invalid named site address")
}

fn valid_character(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'
}

/// Validate a named site's d tag and include a suggested correction where possible.
pub fn validate_id(id: &str) -> Result<()> {
    ensure!(!id.is_empty(), "Site identifier cannot be empty");
    if id.ends_with('-') {
        let suggestion = id.trim_end_matches('-');
        let suggestion = if suggestion.is_empty() {
            "site"
        } else {
            suggestion
        };
        bail!("Site identifier cannot end with a hyphen. Try \"{suggestion}\"");
    }
    let length = id.encode_utf16().count();
    ensure!(
        length <= MAX_ID_LENGTH,
        "Site identifier \"{id}\" is too long ({length} chars, max {MAX_ID_LENGTH}). Try \"{}\"",
        suggest_id(id)
    );
    ensure!(
        id.chars().all(valid_character),
        "Invalid site identifier \"{id}\". Try \"{}\" (lowercase, no underscores, max {MAX_ID_LENGTH} chars)",
        suggest_id(id)
    );
    Ok(())
}

/// Derive a valid d tag from a free-form project or folder name.
pub fn suggest_id(input: &str) -> String {
    let filtered: String = input
        .to_lowercase()
        .replace('_', "-")
        .chars()
        .filter(|&c| valid_character(c))
        .take(MAX_ID_LENGTH)
        .collect();
    match filtered.trim_end_matches('-') {
        "" => "site",
        id => id,
    }
    .to_owned()
}
