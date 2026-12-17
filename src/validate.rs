// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use crate::iban::check_iban_mod97;
use crate::types::ErechnungInvoice;

/// Run EN 16931 / § 14 UStG deterministic 8-rule core screening on a parsed E-Rechnung.
/// Returns `(errors, warnings, info)` covering mandatory header fields (`BT-1`, `BT-2`, `BT-27`),
/// VAT and line-item reconciliation (`BR-CO-15`, `BR-CO-13`, `BR-CO-10`), ISO 13616 IBAN checksums
/// (`BT-84`), and informational XRechnung BuyerReference (`BR-DE-15`, BMF 15.10.2025, Rn. 35a).
///
/// Note: this is a fast deterministic core screening, not a full 200+ rule KoSIT Schematron check.
pub fn validate_invoice(inv: &ErechnungInvoice) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut info = Vec::new();

    if inv
        .invoice_number
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        errors.push("EN16931 BT-1: Rechnungsnummer fehlt im XML".to_string());
    }
    if inv
        .issue_date
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        errors.push("EN16931 BT-2: Rechnungsdatum fehlt im XML".to_string());
    }
    if inv
        .vendor_name
        .as_deref()
        .map(str::trim)
        .unwrap_or("")
        .is_empty()
    {
        errors.push("EN16931 BT-27: Verkäufername fehlt im XML".to_string());
    }

    let net = i128::from(inv.total_net_cents);
    let vat = i128::from(inv.total_vat_cents);
    let gross = i128::from(inv.total_gross_cents);
    if ((net + vat) - gross).abs() > 1 {
        errors.push(format!(
            "EN16931 BR-CO-15: Netto ({net}) + USt ({vat}) != Brutto ({gross})"
        ));
    }

    if !inv.vat_breakdown.is_empty() {
        let vb_net: i128 = inv
            .vat_breakdown
            .iter()
            .map(|r| i128::from(r.net_cents))
            .sum();
        let vb_vat: i128 = inv
            .vat_breakdown
            .iter()
            .map(|r| i128::from(r.vat_cents))
            .sum();
        if (vb_net - net).abs() > 2 || (vb_vat - vat).abs() > 2 {
            warnings.push(format!(
                "EN16931 BR-CO-13: USt-Aufschlüsselung ({vb_net}+{vb_vat}) weicht von Summe ({net}+{vat}) ab"
            ));
        }
    }

    if !inv.line_items.is_empty() {
        let line_sum: i128 = inv
            .line_items
            .iter()
            .map(|li| i128::from(li.net_cents))
            .sum();
        if (line_sum - net).abs() > 2 {
            warnings.push(format!(
                "EN16931 BR-CO-10: Summe der Positionen ({line_sum}) weicht von Netto ({net}) ab"
            ));
        }
    }

    if let Some(ref iban) = inv.vendor_iban {
        if !iban.is_empty() && !check_iban_mod97(iban) {
            let prefix: String = iban.chars().take(8).collect();
            errors.push(format!(
                "EN16931 BT-84: Ungültige IBAN-Prüfsumme (Mod-97) im XML: {prefix}..."
            ));
        }
    }

    if inv.erechnung_profile == "XRECHNUNG"
        && inv
            .buyer_reference
            .as_deref()
            .map(str::trim)
            .unwrap_or("")
            .is_empty()
    {
        info.push(
            "XRechnung BR-DE-15 (Hinweis): Leitweg-ID / BuyerReference (BT-10) fehlt - laut BMF 15.10.2025 (Rn. 35a) ohne umsatzsteuerliche Wirkung im B2B-Verkehr (Pflicht nur für B2G-Rechnungen an öffentliche Auftraggeber)."
                .to_string(),
        );
    }

    (errors, warnings, info)
}
