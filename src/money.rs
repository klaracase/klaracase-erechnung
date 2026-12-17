// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::str::FromStr;
use std::sync::OnceLock;

use regex::Regex;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};

use crate::types::DecimalNumber;

/// Parse a decimal currency string to exact integer cents using `rust_decimal`
/// with `RoundingStrategy::MidpointAwayFromZero` (standard half-up rounding).
pub fn parse_amount_cents(raw: Option<&str>) -> Option<i64> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let normalized = raw.replace(',', ".");
    let dec = Decimal::from_str(&normalized).ok()?;
    let scaled = dec
        .checked_mul(Decimal::from(100))?
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    scaled.to_i64()
}

/// Parse a decimal quantity or VAT rate percentage, returning an integer if whole
/// or a 4-decimal-place rounded float otherwise.
pub fn parse_number(raw: Option<&str>, default: DecimalNumber) -> DecimalNumber {
    let Some(raw) = raw else {
        return default;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return default;
    }
    let normalized = trimmed.replace(',', ".");
    let Ok(dec) = Decimal::from_str(&normalized) else {
        return default;
    };
    let normalized_dec = dec.normalize();
    if normalized_dec.fract().is_zero() {
        if let Some(i) = normalized_dec.to_i64() {
            return DecimalNumber::Int(i);
        }
    }
    let rounded = normalized_dec.round_dp_with_strategy(4, RoundingStrategy::MidpointAwayFromZero);
    match rounded.to_f64() {
        Some(f) => DecimalNumber::Float(f),
        None => default,
    }
}

/// Normalize `YYYYMMDD` (CII format 102) or `YYYY-MM-DD` (UBL/ISO) to `DD.MM.YYYY`.
pub fn parse_iso_or_cii_date(raw: Option<&str>) -> Option<String> {
    static ISO_RE: OnceLock<Regex> = OnceLock::new();
    let re = ISO_RE.get_or_init(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})").expect("valid regex"));

    let s = raw?.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(caps) = re.captures(s) {
        return Some(format!("{}.{}.{}", &caps[3], &caps[2], &caps[1]));
    }
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    if digits.len() == 8 {
        return Some(format!(
            "{}.{}.{}",
            &digits[6..8],
            &digits[4..6],
            &digits[0..4]
        ));
    }
    None
}

/// Detect EN 16931 / XRechnung / Factur-X profile from Guideline/Customization URN.
pub fn detect_profile(guideline_id: Option<&str>) -> String {
    let Some(gid) = guideline_id else {
        return "UNKNOWN".to_string();
    };
    let trimmed = gid.trim();
    if trimmed.is_empty() {
        return "UNKNOWN".to_string();
    }
    let u = trimmed.to_ascii_uppercase();
    if u.contains("XRECHNUNG") {
        "XRECHNUNG".to_string()
    } else if u.contains("PEPPOL") {
        "PEPPOL_BIS_3".to_string()
    } else if u.contains("EXTENDED") {
        "EXTENDED".to_string()
    } else if u.contains("EN16931") || u.contains("COMFORT") {
        "EN16931".to_string()
    } else if u.contains("BASICWL") {
        "BASIC_WL".to_string()
    } else if u.contains("BASIC") {
        "BASIC".to_string()
    } else if u.contains("MINIMUM") {
        "MINIMUM".to_string()
    } else {
        trimmed.chars().take(64).collect()
    }
}

/// Join non-empty trimmed address parts with `", "`.
pub fn format_address(parts: &[Option<String>]) -> Option<String> {
    let cleaned: Vec<&str> = parts
        .iter()
        .filter_map(|p| p.as_deref().map(str::trim))
        .filter(|s| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.join(", "))
    }
}

/// Check if a string looks like an EU VAT ID (`^[A-Z]{2}[A-Z0-9]{7,}$`).
pub fn looks_like_vat_id(s: &str) -> bool {
    static VAT_RE: OnceLock<Regex> = OnceLock::new();
    let re = VAT_RE.get_or_init(|| Regex::new(r"^[A-Z]{2}[A-Z0-9]{7,}$").expect("valid regex"));
    re.is_match(&s.to_ascii_uppercase())
}
