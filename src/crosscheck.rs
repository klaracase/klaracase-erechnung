// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::collections::{BTreeSet, HashMap};
use std::str::FromStr;
use std::sync::OnceLock;

use regex::Regex;
use rust_decimal::prelude::ToPrimitive;
use rust_decimal::{Decimal, RoundingStrategy};

use crate::iban::check_iban_mod97;
use crate::types::ErechnungInvoice;

/// Structured outcome of XML-vs-PDF consistency checking.
#[derive(Debug, Clone, Default)]
pub struct CrosscheckResult {
    pub warnings: Vec<String>,
    pub tamper_flags: Vec<String>,
}

/// Cross-check legally binding XML fields against the visual PDF text layer of a hybrid ZUGFeRD PDF.
///
/// Detects discrepancies between the embedded XML payload and the visible PDF page (such as
/// billing template bugs or XML-only tampering) across IBAN, gross/net/VAT totals, currency,
/// invoice number, issue date, and seller USt-IdNr. (BMF 15.10.2024, Rn. 31-32).
///
/// Limitations: this check detects XML-vs-PDF divergences only; it cannot detect a forged
/// document where both the visual PDF and embedded XML were altered identically.
/// Anti-false-green rule: any discrepancy emits both a human-readable warning and a machine-readable
/// flag, capping the Ampel verdict at `amber` (or `red` if XML errors exist).
pub fn crosscheck_xml_with_visual_text(
    invoice: &ErechnungInvoice,
    visual_text: &str,
) -> CrosscheckResult {
    let mut res = CrosscheckResult::default();
    if visual_text.trim().is_empty() {
        return res;
    }

    let amounts = extract_amounts_cents(visual_text);
    let gross = invoice.total_gross_cents;
    if gross != 0 && !amounts.is_empty() {
        let abs_g = i128::from(gross).abs();
        if !amounts.iter().any(|&a| (abs_g - i128::from(a)).abs() <= 1) {
            res.tamper_flags.push("VISUAL_GROSS_MISMATCH".to_string());
            res.warnings.push(format!(
                "E-Rechnung Sichtprüfung: XML-Brutto ({gross} Cent) fehlt im sichtbaren PDF-Textlayer - XML ist nach § 14 UStG maßgeblich, bitte auf Abweichung prüfen"
            ));
        }
    }

    let net = invoice.total_net_cents;
    if net != 0 && !amounts.is_empty() {
        let abs_n = i128::from(net).abs();
        if !amounts.iter().any(|&a| (abs_n - i128::from(a)).abs() <= 1) {
            res.tamper_flags.push("VISUAL_NET_MISMATCH".to_string());
            res.warnings.push(format!(
                "E-Rechnung Sichtprüfung: XML-Netto ({net} Cent) fehlt im sichtbaren PDF-Textlayer - XML ist nach § 14 UStG maßgeblich, bitte auf Abweichung prüfen"
            ));
        }
    }

    let vat = invoice.total_vat_cents;
    if vat != 0 && !amounts.is_empty() {
        let abs_v = i128::from(vat).abs();
        if !amounts.iter().any(|&a| (abs_v - i128::from(a)).abs() <= 1) {
            res.tamper_flags.push("VISUAL_VAT_MISMATCH".to_string());
            res.warnings.push(format!(
                "E-Rechnung Sichtprüfung: XML-Umsatzsteuer ({vat} Cent) fehlt im sichtbaren PDF-Textlayer - XML ist nach § 14 UStG maßgeblich, bitte auf Abweichung prüfen"
            ));
        }
    }

    let xml_curr = invoice.currency.to_ascii_uppercase();
    let curr_counts = count_currencies(visual_text);
    if let Some((dom_curr, _)) = dominant_currency(&curr_counts) {
        if dom_curr != xml_curr && curr_counts.get(xml_curr.as_str()).copied().unwrap_or(0) == 0 {
            res.tamper_flags
                .push("VISUAL_CURRENCY_MISMATCH".to_string());
            res.warnings.push(format!(
                "E-Rechnung Sichtprüfung: XML-Währung ({xml_curr}) weicht von PDF-Textlayer ({dom_curr}) ab"
            ));
        }
    }

    if let Some(ref xml_iban) = invoice.vendor_iban {
        if !xml_iban.is_empty() {
            let pdf_ibans = extract_valid_ibans(visual_text);
            let upper_xml_iban = xml_iban.to_ascii_uppercase();
            if !pdf_ibans.is_empty() && !pdf_ibans.contains(&upper_xml_iban) {
                res.tamper_flags.push("VISUAL_IBAN_MISMATCH".to_string());
                res.warnings.push(
                    "E-Rechnung Sichtprüfung: XML-IBAN weicht von sichtbarer PDF-IBAN ab - Zahlungsempfänger prüfen!"
                        .to_string(),
                );
            }
        }
    }

    if let Some(ref inv_no) = invoice.invoice_number {
        let compact_no: String = inv_no
            .chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(char::to_uppercase)
            .collect();
        if compact_no.chars().count() >= 3
            && !visual_contains_token(visual_text, &compact_no, false)
        {
            res.tamper_flags
                .push("VISUAL_INVOICE_NUMBER_MISMATCH".to_string());
            res.warnings.push(format!(
                "E-Rechnung Sichtprüfung: XML-Rechnungsnummer ({}) fehlt im sichtbaren PDF-Textlayer - bitte auf Abweichung prüfen",
                inv_no.trim()
            ));
        }
    }

    if let Some(ref issue_date) = invoice.issue_date {
        if let Some((y, m, d)) = parse_ymd(issue_date) {
            if !visual_contains_date(visual_text, y, m, d) {
                res.tamper_flags.push("VISUAL_DATE_MISMATCH".to_string());
                res.warnings.push(format!(
                    "E-Rechnung Sichtprüfung: XML-Rechnungsdatum ({}) fehlt im sichtbaren PDF-Textlayer - bitte auf Abweichung prüfen",
                    issue_date.trim()
                ));
            }
        }
    }

    if let Some(ref ust_id) = invoice.vendor_ust_id {
        let compact_ust: String = ust_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .map(|c| c.to_ascii_uppercase())
            .collect();
        if !compact_ust.is_empty() && !visual_contains_token(visual_text, &compact_ust, true) {
            res.tamper_flags.push("VISUAL_UST_ID_MISMATCH".to_string());
            res.warnings.push(format!(
                "E-Rechnung Sichtprüfung: XML-USt-IdNr. ({}) fehlt im sichtbaren PDF-Textlayer - bitte auf Abweichung prüfen",
                ust_id.trim()
            ));
        }
    }

    res
}

fn is_money_left_boundary(text: &str, start: usize) -> bool {
    if start == 0 {
        return true;
    }
    let prev = text[..start].chars().next_back().unwrap_or(' ');
    !(prev.is_ascii_alphanumeric() || prev == '.' || prev == ',')
}

fn is_money_right_boundary(text: &str, end: usize) -> bool {
    if end >= text.len() {
        return true;
    }
    let next = text[end..].chars().next().unwrap_or(' ');
    !(next.is_ascii_digit() || next == '.' || next == ',')
}

fn decimal_to_abs_cents(raw: &str) -> Option<i64> {
    let dec = Decimal::from_str(raw).ok()?;
    let scaled = dec
        .checked_mul(Decimal::from(100))?
        .round_dp_with_strategy(0, RoundingStrategy::MidpointAwayFromZero);
    scaled.to_i64().map(i64::saturating_abs)
}

/// Extract all plausible monetary values (in absolute integer cents) from visual PDF text
/// using exact `rust_decimal` math.
pub fn extract_amounts_cents(text: &str) -> BTreeSet<i64> {
    static DE_MONEY_RE: OnceLock<Regex> = OnceLock::new();
    static EN_MONEY_RE: OnceLock<Regex> = OnceLock::new();
    static WHOLE_CURR_RE: OnceLock<Regex> = OnceLock::new();

    let de_re = DE_MONEY_RE.get_or_init(|| {
        Regex::new(r"-?\d{1,3}(?:[.\s\u{00a0}]\d{3})*,\d{2}|-?\d+,\d{2}").expect("valid DE regex")
    });
    let en_re = EN_MONEY_RE.get_or_init(|| {
        Regex::new(r"-?\d{1,3}(?:[,\s\u{00a0}]\d{3})*\.\d{2}|-?\d+\.\d{2}").expect("valid EN regex")
    });
    let whole_re = WHOLE_CURR_RE.get_or_init(|| {
        Regex::new(r"(?:(?:€|\$|£|EUR|USD|GBP|CHF)[ \t]*(\d{1,6})|(\d{1,6})[ \t]*(?:€|\$|£|EUR|USD|GBP|CHF))")
            .expect("valid whole curr regex")
    });

    let mut out = BTreeSet::new();

    for m in de_re.find_iter(text) {
        if !is_money_left_boundary(text, m.start()) || !is_money_right_boundary(text, m.end()) {
            continue;
        }
        let cleaned: String = m
            .as_str()
            .chars()
            .filter(|&c| !c.is_whitespace() && c != '\u{00a0}' && c != '.')
            .map(|c| if c == ',' { '.' } else { c })
            .collect();
        if let Some(cents) = decimal_to_abs_cents(&cleaned) {
            out.insert(cents);
        }
    }

    for m in en_re.find_iter(text) {
        if !is_money_left_boundary(text, m.start()) || !is_money_right_boundary(text, m.end()) {
            continue;
        }
        let cleaned: String = m
            .as_str()
            .chars()
            .filter(|&c| !c.is_whitespace() && c != '\u{00a0}' && c != ',')
            .collect();
        if let Some(cents) = decimal_to_abs_cents(&cleaned) {
            out.insert(cents);
        }
    }

    for caps in whole_re.captures_iter(text) {
        let m = caps.get(0).expect("group 0");
        let grp = caps.get(1).or_else(|| caps.get(2));
        if let Some(g) = grp {
            if !is_money_left_boundary(text, m.start()) || !is_money_right_boundary(text, m.end()) {
                continue;
            }
            if let Ok(val) = g.as_str().parse::<i64>() {
                // Exclude 4-digit calendar years (e.g. "2025 EUR" in headers/footers)
                if !(1990..=2035).contains(&val) {
                    out.insert(val * 100);
                }
            }
        }
    }

    out
}

/// Count currency mentions (EUR, USD, GBP, CHF) in visual PDF text.
pub fn count_currencies(text: &str) -> HashMap<&'static str, usize> {
    static EUR_RE: OnceLock<Regex> = OnceLock::new();
    static USD_RE: OnceLock<Regex> = OnceLock::new();
    static GBP_RE: OnceLock<Regex> = OnceLock::new();
    static CHF_RE: OnceLock<Regex> = OnceLock::new();

    let patterns: [(&'static str, &Regex); 4] = [
        (
            "EUR",
            EUR_RE.get_or_init(|| Regex::new(r"(?i)(€|\bEUR\b|\bEuro\b)").expect("valid EUR")),
        ),
        (
            "USD",
            USD_RE.get_or_init(|| {
                Regex::new(r"(?i)(\$\s*\d|\bUSD\b|\bUS\$|\bUS-Dollar\b)").expect("valid USD")
            }),
        ),
        (
            "GBP",
            GBP_RE.get_or_init(|| Regex::new(r"(?i)(£|\bGBP\b)").expect("valid GBP")),
        ),
        (
            "CHF",
            CHF_RE.get_or_init(|| Regex::new(r"(?i)(\bCHF\b|\bSFr\.?)").expect("valid CHF")),
        ),
    ];

    let mut counts = HashMap::new();
    for (code, re) in patterns {
        let c = re.find_iter(text).count();
        if c > 0 {
            counts.insert(code, c);
        }
    }
    counts
}

fn dominant_currency(counts: &HashMap<&'static str, usize>) -> Option<(&'static str, usize)> {
    counts
        .iter()
        .max_by(|(k1, v1), (k2, v2)| v1.cmp(v2).then_with(|| k2.cmp(k1)))
        .map(|(&k, &v)| (k, v))
}

/// Extract Mod-97-valid vendor IBANs from visual text, skipping customer direct-debit / SEPA mandate lines.
pub fn extract_valid_ibans(text: &str) -> Vec<String> {
    static DEBIT_RE: OnceLock<Regex> = OnceLock::new();
    static IBAN_CAND_RE: OnceLock<Regex> = OnceLock::new();

    let debit_re = DEBIT_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(lastschrift|sepa-?mandat|sepa-?basislastschrift|ihrem\s+konto|ihr\s+konto|abbuchung\s+von|einzugsermächtigung|eingezogen)\b",
        )
        .expect("valid debit regex")
    });
    let cand_re = IBAN_CAND_RE.get_or_init(|| {
        Regex::new(r"\b([A-Z]{2}\d{2}(?:[\s\-]?[A-Z0-9]){10,30})\b").expect("valid iban regex")
    });

    let mut found = Vec::new();
    for line in text.lines() {
        if debit_re.is_match(line) {
            continue;
        }
        let upper = line.to_uppercase();
        for caps in cand_re.captures_iter(&upper) {
            let compact: String = caps[1]
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .collect();
            let mut candidates = vec![compact.clone()];
            if compact.starts_with("DE") && compact.len() > 22 {
                candidates.push(compact[..22].to_string());
            }
            for cand in candidates {
                if (15..=34).contains(&cand.len())
                    && !found.contains(&cand)
                    && check_iban_mod97(&cand)
                {
                    found.push(cand);
                    break;
                }
            }
        }
    }
    found
}

fn is_ignorable_separator(c: char, ignore_separators: bool) -> bool {
    c.is_whitespace() || (ignore_separators && matches!(c, '-' | '.' | '/'))
}

fn visual_contains_token(
    visual_text: &str,
    needle_upper_compact: &str,
    ignore_separators: bool,
) -> bool {
    let needle: Vec<char> = needle_upper_compact.chars().collect();
    if needle.is_empty() {
        return false;
    }
    for line in visual_text.lines() {
        let chars: Vec<char> = line.chars().flat_map(char::to_uppercase).collect();
        for start in 0..chars.len() {
            if chars[start] != needle[0] {
                continue;
            }
            if start > 0 && chars[start - 1].is_alphanumeric() {
                continue;
            }
            let mut j = start + 1;
            let mut k = 1;
            while k < needle.len() && j < chars.len() {
                if chars[j] == needle[k] {
                    j += 1;
                    k += 1;
                } else if is_ignorable_separator(chars[j], ignore_separators) {
                    j += 1;
                } else {
                    break;
                }
            }
            if k == needle.len() && (j == chars.len() || !chars[j].is_alphanumeric()) {
                return true;
            }
        }
    }
    false
}

fn parse_ymd(raw: &str) -> Option<(u32, u32, u32)> {
    let s = raw.trim();
    let dot_parts: Vec<&str> = s.split('.').collect();
    if dot_parts.len() == 3 {
        let d: u32 = dot_parts[0].trim().parse().ok()?;
        let m: u32 = dot_parts[1].trim().parse().ok()?;
        let y: u32 = dot_parts[2].trim().parse().ok()?;
        if (1..=31).contains(&d) && (1..=12).contains(&m) && (1900..=2999).contains(&y) {
            return Some((y, m, d));
        }
    }
    let dash_parts: Vec<&str> = s.split('-').collect();
    if dash_parts.len() == 3 {
        let y: u32 = dash_parts[0].trim().parse().ok()?;
        let m: u32 = dash_parts[1].trim().parse().ok()?;
        let d: u32 = dash_parts[2].trim().parse().ok()?;
        if (1..=31).contains(&d) && (1..=12).contains(&m) && (1900..=2999).contains(&y) {
            return Some((y, m, d));
        }
    }
    None
}

fn month_tokens(month: u32) -> &'static [&'static str] {
    match month {
        1 => &["januar", "jan.", "jan", "january"],
        2 => &["februar", "feb.", "feb", "february"],
        3 => &[
            "märz", "maerz", "mär.", "mär", "mrz.", "mrz", "march", "mar.", "mar",
        ],
        4 => &["april", "apr.", "apr"],
        5 => &["mai", "may"],
        6 => &["juni", "jun.", "jun", "june"],
        7 => &["juli", "jul.", "jul", "july"],
        8 => &["august", "aug.", "aug"],
        9 => &["september", "sept.", "sept", "sep.", "sep"],
        10 => &["oktober", "okt.", "okt", "october", "oct.", "oct"],
        11 => &["november", "nov.", "nov"],
        12 => &["dezember", "dez.", "dez", "december", "dec.", "dec"],
        _ => &[],
    }
}

fn contains_with_boundary(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return false;
    }
    let starts_alpha = needle.chars().next().is_some_and(char::is_alphabetic);
    let mut offset = 0usize;
    while let Some(rel) = haystack[offset..].find(needle) {
        let start = offset + rel;
        let end = start + needle.len();
        let before_ok = if start == 0 {
            true
        } else {
            let prev = haystack[..start].chars().next_back().unwrap_or(' ');
            if starts_alpha {
                !prev.is_alphanumeric()
            } else {
                !prev.is_ascii_digit()
            }
        };
        let after_ok = if end == haystack.len() {
            true
        } else {
            let next = haystack[end..].chars().next().unwrap_or(' ');
            !next.is_ascii_digit()
        };
        if before_ok && after_ok {
            return true;
        }
        offset = start + needle.chars().next().map_or(1, char::len_utf8);
    }
    false
}

fn visual_contains_date(visual_text: &str, y: u32, m: u32, d: u32) -> bool {
    let mut norm = String::with_capacity(visual_text.len());
    let mut prev_ws = false;
    for ch in visual_text.chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                norm.push(' ');
                prev_ws = true;
            }
        } else {
            for lc in ch.to_lowercase() {
                norm.push(lc);
            }
            prev_ws = false;
        }
    }

    let yy = y % 100;
    let numeric_candidates = [
        format!("{d:02}.{m:02}.{y:04}"),
        format!("{d}.{m}.{y:04}"),
        format!("{d}.{m:02}.{y:04}"),
        format!("{d:02}.{m}.{y:04}"),
        format!("{d:02}. {m:02}. {y:04}"),
        format!("{d}. {m}. {y:04}"),
        format!("{d}. {m:02}. {y:04}"),
        format!("{d:02}. {m}. {y:04}"),
        format!("{y:04}-{m:02}-{d:02}"),
        format!("{y:04}/{m:02}/{d:02}"),
        format!("{d:02}/{m:02}/{y:04}"),
        format!("{d}/{m}/{y:04}"),
        format!("{d:02}.{m:02}.{yy:02}"),
        format!("{d}.{m}.{yy:02}"),
        format!("{d}.{m:02}.{yy:02}"),
        format!("{d:02}.{m}.{yy:02}"),
    ];
    for cand in &numeric_candidates {
        if contains_with_boundary(&norm, cand) {
            return true;
        }
    }

    for &mn in month_tokens(m) {
        let written_candidates = [
            format!("{d:02}. {mn} {y:04}"),
            format!("{d}. {mn} {y:04}"),
            format!("{d:02}.{mn} {y:04}"),
            format!("{d}.{mn} {y:04}"),
            format!("{d:02} {mn} {y:04}"),
            format!("{d} {mn} {y:04}"),
            format!("{mn} {d:02}, {y:04}"),
            format!("{mn} {d}, {y:04}"),
            format!("{mn} {d:02} {y:04}"),
            format!("{mn} {d} {y:04}"),
        ];
        for cand in &written_candidates {
            if contains_with_boundary(&norm, cand) {
                return true;
            }
        }
    }

    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_date_matching_formats() {
        assert!(visual_contains_date("Datum: 17.12.2026", 2026, 12, 17));
        assert!(visual_contains_date("Date: 2026-12-17", 2026, 12, 17));
        assert!(visual_contains_date(
            "Düsseldorf, 17. Dezember 2026",
            2026,
            12,
            17
        ));
        assert!(visual_contains_date("17. Dez. 2026", 2026, 12, 17));
        assert!(visual_contains_date("17.12.26", 2026, 12, 17));
        assert!(visual_contains_date("5. März 2026", 2026, 3, 5));
        assert!(visual_contains_date("05.03.2026", 2026, 3, 5));
        assert!(visual_contains_date("December 17, 2026", 2026, 12, 17));
        assert!(!visual_contains_date("Datum: 18.12.2026", 2026, 12, 17));
        assert!(!visual_contains_date("117.12.2026", 2026, 12, 17));
        assert!(!visual_contains_date("17.12.20260", 2026, 12, 17));
    }

    #[test]
    fn test_token_matching_for_invoice_number_and_ust_id() {
        assert!(visual_contains_token(
            "Rechnungsnummer: RE-2026-4812",
            "RE-2026-4812",
            false
        ));
        assert!(visual_contains_token(
            "Nr: re-2026- 4812",
            "RE-2026-4812",
            false
        ));
        assert!(!visual_contains_token(
            "Rechnung RE-2026-48120",
            "RE-2026-4812",
            false
        ));
        assert!(visual_contains_token(
            "USt-IdNr.: DE 123 456 789",
            "DE123456789",
            true
        ));
        assert!(visual_contains_token(
            "VAT: DE-123-456-789",
            "DE123456789",
            true
        ));
        assert!(!visual_contains_token(
            "USt-IdNr.: DE1234567890",
            "DE123456789",
            true
        ));
        assert!(!visual_contains_token(
            "USt-IdNr.: DE999888777",
            "DE123456789",
            true
        ));
    }
}
