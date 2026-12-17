// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

/// Remove all whitespace and convert IBAN to uppercase ASCII.
pub fn normalize_iban(iban: &str) -> String {
    iban.chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

/// Validate IBAN structure and ISO 13616 Mod-97 checksum.
///
/// Rules:
/// - Must match `^[A-Z]{2}\d{2}[A-Z0-9]{11,30}$`
/// - German IBANs (`DE...`) must be exactly 22 characters
/// - Rearranged `iban[4..] + iban[..4]` with A=10..Z=35 must satisfy `mod 97 == 1`
pub fn check_iban_mod97(iban: &str) -> bool {
    let clean = normalize_iban(iban);
    let bytes = clean.as_bytes();
    let len = bytes.len();

    // Minimum length: 2 country + 2 check + 11 BBAN = 15; max = 34
    if !(15..=34).contains(&len) {
        return false;
    }
    if !bytes[0].is_ascii_uppercase()
        || !bytes[1].is_ascii_uppercase()
        || !bytes[2].is_ascii_digit()
        || !bytes[3].is_ascii_digit()
    {
        return false;
    }
    if !bytes[4..]
        .iter()
        .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    {
        return false;
    }
    if clean.starts_with("DE") && len != 22 {
        return false;
    }

    // Streaming Mod-97 on rearranged string (bytes[4..] followed by bytes[..4])
    let mut rem: u32 = 0;
    for &b in bytes[4..].iter().chain(bytes[..4].iter()) {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else {
            let val = u32::from(b - b'A' + 10);
            rem = (rem * 100 + val) % 97;
        }
    }
    rem == 1
}
