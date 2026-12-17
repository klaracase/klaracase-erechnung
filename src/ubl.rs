// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use roxmltree::Node;

use crate::iban::normalize_iban;
use crate::money::{
    detect_profile, format_address, looks_like_vat_id, parse_amount_cents, parse_iso_or_cii_date,
    parse_number,
};
use crate::types::{DecimalNumber, ErechnungInvoice, LineItem, ValidationError, VatBreakdownRow};
use crate::xml_security::{find_nodes, find_text, node_text};

/// Select `TaxTotal/TaxAmount` matching `DocumentCurrencyCode`.
fn find_ubl_tax_total_cents(root: Node<'_, '_>, currency: &str) -> Option<i64> {
    let mut fallback: Option<i64> = None;
    for tt in find_nodes(root, &["TaxTotal"]) {
        for ch in tt.children() {
            if !ch.is_element() || ch.tag_name().name() != "TaxAmount" {
                continue;
            }
            let text = node_text(ch);
            let Some(val) = parse_amount_cents(text.as_deref()) else {
                continue;
            };
            let cid = ch
                .attribute("currencyID")
                .unwrap_or("")
                .trim()
                .to_ascii_uppercase();
            if cid == currency {
                return Some(val);
            }
            if cid.is_empty() && fallback.is_none() {
                fallback = Some(val);
            }
        }
    }
    fallback
}

/// Parse OASIS UBL 2.1 `Invoice` or `CreditNote` (XRechnung UBL / PEPPOL BIS 3.0).
pub fn parse_ubl_root(root: Node<'_, '_>) -> Result<ErechnungInvoice, ValidationError> {
    let rname = root.tag_name().name();
    let is_credit_root = rname == "CreditNote";

    let customization = find_text(root, &["CustomizationID"]);
    let profile = detect_profile(customization.as_deref());
    let inv_num = find_text(root, &["ID"]);
    let type_code = if is_credit_root {
        find_text(root, &["CreditNoteTypeCode"]).unwrap_or_else(|| "381".to_string())
    } else {
        find_text(root, &["InvoiceTypeCode"]).unwrap_or_else(|| "380".to_string())
    };
    let is_credit_note = is_credit_root || type_code == "381" || type_code == "384";

    let issue_date = parse_iso_or_cii_date(find_text(root, &["IssueDate"]).as_deref());
    let due_date = parse_iso_or_cii_date(find_text(root, &["DueDate"]).as_deref());
    let buyer_ref = find_text(root, &["BuyerReference"]);
    let currency = find_text(root, &["DocumentCurrencyCode"])
        .unwrap_or_else(|| "EUR".to_string())
        .to_ascii_uppercase();

    let sp_start =
        parse_iso_or_cii_date(find_text(root, &["InvoicePeriod", "StartDate"]).as_deref());
    let sp_end = parse_iso_or_cii_date(find_text(root, &["InvoicePeriod", "EndDate"]).as_deref());
    let service_period = match (sp_start, sp_end) {
        (Some(s), Some(e)) => Some(format!("{s} - {e}")),
        (Some(s), None) => Some(s),
        (None, Some(e)) => Some(e),
        (None, None) => None,
    };

    let supplier = find_nodes(root, &["AccountingSupplierParty", "Party"])
        .into_iter()
        .next();
    let customer = find_nodes(root, &["AccountingCustomerParty", "Party"])
        .into_iter()
        .next();

    let mut vendor_name: Option<String> = None;
    let mut vendor_addr: Option<String> = None;
    let mut vendor_ust: Option<String> = None;
    let mut vendor_stnr: Option<String> = None;

    if let Some(sup) = supplier {
        vendor_name = find_text(sup, &["PartyLegalEntity", "RegistrationName"])
            .or_else(|| find_text(sup, &["PartyName", "Name"]));
        vendor_addr = format_address(&[
            find_text(sup, &["PostalAddress", "StreetName"]),
            find_text(sup, &["PostalAddress", "PostalZone"]),
            find_text(sup, &["PostalAddress", "CityName"]),
            find_text(sup, &["PostalAddress", "Country", "IdentificationCode"]),
        ]);
        for pts in find_nodes(sup, &["PartyTaxScheme"]) {
            let Some(cid) = find_text(pts, &["CompanyID"]) else {
                continue;
            };
            let scheme_id = find_text(pts, &["TaxScheme", "ID"])
                .unwrap_or_default()
                .to_ascii_uppercase();
            if scheme_id == "VAT" || looks_like_vat_id(&cid) {
                if vendor_ust.is_none() {
                    vendor_ust = Some(cid);
                }
            } else if vendor_stnr.is_none() {
                vendor_stnr = Some(cid);
            }
        }
    }

    let mut customer_name: Option<String> = None;
    let mut customer_addr: Option<String> = None;
    if let Some(cust) = customer {
        customer_name = find_text(cust, &["PartyLegalEntity", "RegistrationName"])
            .or_else(|| find_text(cust, &["PartyName", "Name"]));
        customer_addr = format_address(&[
            find_text(cust, &["PostalAddress", "StreetName"]),
            find_text(cust, &["PostalAddress", "PostalZone"]),
            find_text(cust, &["PostalAddress", "CityName"]),
            find_text(cust, &["PostalAddress", "Country", "IdentificationCode"]),
        ]);
    }

    let iban = find_text(root, &["PaymentMeans", "PayeeFinancialAccount", "ID"])
        .map(|s| normalize_iban(&s));
    let bic = find_text(
        root,
        &[
            "PaymentMeans",
            "PayeeFinancialAccount",
            "FinancialInstitutionBranch",
            "ID",
        ],
    );

    let lmt = find_nodes(root, &["LegalMonetaryTotal"])
        .into_iter()
        .next()
        .ok_or_else(|| ValidationError::MissingRequiredElement("LegalMonetaryTotal".to_string()))?;
    let net_cents = parse_amount_cents(find_text(lmt, &["TaxExclusiveAmount"]).as_deref());
    let gross_cents = parse_amount_cents(find_text(lmt, &["TaxInclusiveAmount"]).as_deref())
        .or_else(|| parse_amount_cents(find_text(lmt, &["PayableAmount"]).as_deref()))
        .ok_or_else(|| {
            ValidationError::MissingRequiredElement("TaxInclusiveAmount/PayableAmount".to_string())
        })?;
    let vat_cents = find_ubl_tax_total_cents(root, &currency);

    let mut reverse_charge = false;
    let mut vat_breakdown = Vec::new();
    for sub in find_nodes(root, &["TaxTotal", "TaxSubtotal"]) {
        let cat_code = find_text(sub, &["TaxCategory", "ID"])
            .unwrap_or_default()
            .to_ascii_uppercase();
        if cat_code == "AE" {
            reverse_charge = true;
        }
        let rate_out = parse_number(
            find_text(sub, &["TaxCategory", "Percent"]).as_deref(),
            DecimalNumber::Int(0),
        );
        let basis_c = parse_amount_cents(find_text(sub, &["TaxableAmount"]).as_deref());
        let calc_c = parse_amount_cents(find_text(sub, &["TaxAmount"]).as_deref());
        if let Some(mut basis) = basis_c {
            let mut vc = calc_c.unwrap_or(0);
            if is_credit_note && basis > 0 {
                basis = basis.saturating_neg();
                vc = vc.saturating_neg();
            }
            vat_breakdown.push(VatBreakdownRow {
                rate_pct: rate_out,
                category_code: if cat_code.is_empty() {
                    None
                } else {
                    Some(cat_code)
                },
                net_cents: basis,
                vat_cents: vc,
                gross_cents: basis.saturating_add(vc),
            });
        }
    }

    let line_tag = if is_credit_root {
        "CreditNoteLine"
    } else {
        "InvoiceLine"
    };
    let qty_tag = if is_credit_root {
        "CreditedQuantity"
    } else {
        "InvoicedQuantity"
    };

    let mut line_items = Vec::new();
    for (idx, li) in find_nodes(root, &[line_tag]).into_iter().enumerate() {
        let pos_idx = idx + 1;
        let pos_raw = find_text(li, &["ID"]);
        let desc = find_text(li, &["Item", "Name"])
            .or_else(|| find_text(li, &["Item", "Description"]))
            .unwrap_or_else(|| format!("Position {pos_idx}"));
        let qty_node = find_nodes(li, &[qty_tag]).into_iter().next();
        let qty_text = qty_node.and_then(node_text);
        let qty = parse_number(qty_text.as_deref(), DecimalNumber::Int(1));
        let unit = qty_node
            .and_then(|n| n.attribute("unitCode"))
            .filter(|s| !s.is_empty())
            .unwrap_or("Stk")
            .to_string();
        let unit_p = parse_amount_cents(find_text(li, &["Price", "PriceAmount"]).as_deref());
        let line_net = parse_amount_cents(find_text(li, &["LineExtensionAmount"]).as_deref());
        let line_rate = parse_number(
            find_text(li, &["Item", "ClassifiedTaxCategory", "Percent"]).as_deref(),
            DecimalNumber::Int(0),
        );
        if let Some(mut ln) = line_net {
            if is_credit_note && ln > 0 {
                ln = ln.saturating_neg();
            }
            let position = pos_raw
                .as_deref()
                .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                .and_then(|s| s.parse::<usize>().ok())
                .unwrap_or(pos_idx);
            line_items.push(LineItem {
                position,
                description: desc,
                quantity: qty,
                unit,
                unit_price_cents: unit_p.unwrap_or_else(|| ln.saturating_abs()),
                vat_rate_pct: line_rate,
                net_cents: ln,
            });
        }
    }

    let mut net_out = net_cents.unwrap_or(gross_cents);
    let mut vat_out = vat_cents.unwrap_or(0);
    let mut gross_out = gross_cents;
    if is_credit_note && gross_out > 0 {
        net_out = net_out.saturating_neg();
        vat_out = vat_out.saturating_neg();
        gross_out = gross_out.saturating_neg();
    }

    let fmt_tag = if is_credit_root {
        "xrechnung_ubl_creditnote"
    } else {
        "xrechnung_ubl_invoice"
    };

    Ok(ErechnungInvoice {
        doc_type: "rechnung".to_string(),
        invoice_number: inv_num,
        issue_date,
        due_date,
        service_period,
        buyer_reference: buyer_ref,
        currency,
        vendor_name,
        vendor_address: vendor_addr,
        vendor_ust_id: vendor_ust,
        vendor_steuernummer: vendor_stnr,
        vendor_iban: iban,
        vendor_bic: bic,
        customer_name,
        customer_address: customer_addr,
        reverse_charge,
        is_credit_note,
        type_code,
        line_items,
        vat_breakdown,
        total_net_cents: net_out,
        total_vat_cents: vat_out,
        total_gross_cents: gross_out,
        erechnung_format: fmt_tag.to_string(),
        erechnung_profile: profile,
        source: "erechnung_xml".to_string(),
    })
}
