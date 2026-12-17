// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use roxmltree::Node;

use crate::iban::normalize_iban;
use crate::money::{
    detect_profile, format_address, looks_like_vat_id, parse_amount_cents, parse_iso_or_cii_date,
    parse_number,
};
use crate::types::{DecimalNumber, ErechnungInvoice, LineItem, ValidationError, VatBreakdownRow};
use crate::xml_security::{find_nodes, find_text, node_text};

/// Select `TaxTotalAmount` matching `InvoiceCurrencyCode` (avoids accounting-currency duplicates).
fn find_cii_tax_total_cents(settlement: Node<'_, '_>, currency: &str) -> Option<i64> {
    let summ = settlement.children().find(|ch| {
        ch.is_element() && ch.tag_name().name() == "SpecifiedTradeSettlementHeaderMonetarySummation"
    })?;
    let mut fallback: Option<i64> = None;
    for ch in summ.children() {
        if !ch.is_element() || ch.tag_name().name() != "TaxTotalAmount" {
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
    fallback
}

/// Parse UN/CEFACT Cross-Industry Invoice (ZUGFeRD 2.x / Factur-X / XRechnung CII).
pub fn parse_cii_root(root: Node<'_, '_>) -> Result<ErechnungInvoice, ValidationError> {
    let guideline = find_text(
        root,
        &[
            "ExchangedDocumentContext",
            "GuidelineSpecifiedDocumentContextParameter",
            "ID",
        ],
    );
    let profile = detect_profile(guideline.as_deref());
    let inv_num = find_text(root, &["ExchangedDocument", "ID"]);
    let type_code =
        find_text(root, &["ExchangedDocument", "TypeCode"]).unwrap_or_else(|| "380".to_string());
    let is_credit_note = type_code == "381" || type_code == "384";
    let issue_date = parse_iso_or_cii_date(
        find_text(
            root,
            &["ExchangedDocument", "IssueDateTime", "DateTimeString"],
        )
        .as_deref(),
    );

    let trade = find_nodes(root, &["SupplyChainTradeTransaction"])
        .into_iter()
        .next()
        .ok_or_else(|| {
            ValidationError::MissingRequiredElement("SupplyChainTradeTransaction".to_string())
        })?;

    let agreement = find_nodes(trade, &["ApplicableHeaderTradeAgreement"])
        .into_iter()
        .next();
    let settlement = find_nodes(trade, &["ApplicableHeaderTradeSettlement"])
        .into_iter()
        .next()
        .ok_or_else(|| {
            ValidationError::MissingRequiredElement("ApplicableHeaderTradeSettlement".to_string())
        })?;

    let buyer_ref = agreement.and_then(|a| find_text(a, &["BuyerReference"]));
    let vendor_name = agreement.and_then(|a| find_text(a, &["SellerTradeParty", "Name"]));
    let customer_name = agreement.and_then(|a| find_text(a, &["BuyerTradeParty", "Name"]));

    let mut vendor_ust: Option<String> = None;
    let mut vendor_stnr: Option<String> = None;
    let mut vendor_addr: Option<String> = None;
    let mut customer_addr: Option<String> = None;

    if let Some(agr) = agreement {
        if let Some(s0) = find_nodes(agr, &["SellerTradeParty"]).into_iter().next() {
            vendor_addr = format_address(&[
                find_text(s0, &["PostalTradeAddress", "LineOne"]),
                find_text(s0, &["PostalTradeAddress", "PostcodeCode"]),
                find_text(s0, &["PostalTradeAddress", "CityName"]),
                find_text(s0, &["PostalTradeAddress", "CountryID"]),
            ]);
            for reg in find_nodes(s0, &["SpecifiedTaxRegistration", "ID"]) {
                let scheme = reg
                    .attribute("schemeID")
                    .unwrap_or("")
                    .trim()
                    .to_ascii_uppercase();
                let Some(val) = node_text(reg) else {
                    continue;
                };
                if scheme == "VA" || (scheme.is_empty() && looks_like_vat_id(&val)) {
                    if vendor_ust.is_none() {
                        vendor_ust = Some(val);
                    }
                } else if scheme == "FC" {
                    if vendor_stnr.is_none() {
                        vendor_stnr = Some(val);
                    }
                } else if vendor_ust.is_none() {
                    vendor_ust = Some(val);
                }
            }
        }
        if let Some(b0) = find_nodes(agr, &["BuyerTradeParty"]).into_iter().next() {
            customer_addr = format_address(&[
                find_text(b0, &["PostalTradeAddress", "LineOne"]),
                find_text(b0, &["PostalTradeAddress", "PostcodeCode"]),
                find_text(b0, &["PostalTradeAddress", "CityName"]),
                find_text(b0, &["PostalTradeAddress", "CountryID"]),
            ]);
        }
    }

    let currency = find_text(settlement, &["InvoiceCurrencyCode"])
        .unwrap_or_else(|| "EUR".to_string())
        .to_ascii_uppercase();
    let iban = find_text(
        settlement,
        &[
            "SpecifiedTradeSettlementPaymentMeans",
            "PayeePartyCreditorFinancialAccount",
            "IBANID",
        ],
    )
    .map(|s| normalize_iban(&s));
    let bic = find_text(
        settlement,
        &[
            "SpecifiedTradeSettlementPaymentMeans",
            "PayeeSpecifiedCreditorFinancialInstitution",
            "BICID",
        ],
    );
    let due_date = parse_iso_or_cii_date(
        find_text(
            settlement,
            &[
                "SpecifiedTradePaymentTerms",
                "DueDateDateTime",
                "DateTimeString",
            ],
        )
        .as_deref(),
    );
    let sp_start = parse_iso_or_cii_date(
        find_text(
            settlement,
            &["BillingSpecifiedPeriod", "StartDateTime", "DateTimeString"],
        )
        .as_deref(),
    );
    let sp_end = parse_iso_or_cii_date(
        find_text(
            settlement,
            &["BillingSpecifiedPeriod", "EndDateTime", "DateTimeString"],
        )
        .as_deref(),
    );
    let service_period = match (sp_start, sp_end) {
        (Some(s), Some(e)) => Some(format!("{s} - {e}")),
        (Some(s), None) => Some(s),
        (None, Some(e)) => Some(e),
        (None, None) => None,
    };

    let net_cents = parse_amount_cents(
        find_text(
            settlement,
            &[
                "SpecifiedTradeSettlementHeaderMonetarySummation",
                "TaxBasisTotalAmount",
            ],
        )
        .as_deref(),
    );
    let vat_cents = find_cii_tax_total_cents(settlement, &currency);
    let gross_cents = parse_amount_cents(
        find_text(
            settlement,
            &[
                "SpecifiedTradeSettlementHeaderMonetarySummation",
                "GrandTotalAmount",
            ],
        )
        .as_deref(),
    )
    .ok_or_else(|| ValidationError::MissingRequiredElement("GrandTotalAmount".to_string()))?;

    let mut reverse_charge = false;
    let mut vat_breakdown = Vec::new();
    for ch in settlement.children() {
        if !ch.is_element() || ch.tag_name().name() != "ApplicableTradeTax" {
            continue;
        }
        let cat_code = find_text(ch, &["CategoryCode"])
            .unwrap_or_default()
            .to_ascii_uppercase();
        if cat_code == "AE" {
            reverse_charge = true;
        }
        let rate_out = parse_number(
            find_text(ch, &["RateApplicablePercent"]).as_deref(),
            DecimalNumber::Int(0),
        );
        let basis_c = parse_amount_cents(find_text(ch, &["BasisAmount"]).as_deref());
        let calc_c = parse_amount_cents(find_text(ch, &["CalculatedAmount"]).as_deref());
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

    let mut line_items = Vec::new();
    for (idx, li) in find_nodes(trade, &["IncludedSupplyChainTradeLineItem"])
        .into_iter()
        .enumerate()
    {
        let pos_idx = idx + 1;
        let pos_raw = find_text(li, &["AssociatedDocumentLineDocument", "LineID"]);
        let desc = find_text(li, &["SpecifiedTradeProduct", "Name"])
            .unwrap_or_else(|| format!("Position {pos_idx}"));
        let qty_node = find_nodes(li, &["SpecifiedLineTradeDelivery", "BilledQuantity"])
            .into_iter()
            .next();
        let qty_text = qty_node.and_then(node_text);
        let qty = parse_number(qty_text.as_deref(), DecimalNumber::Int(1));
        let unit = qty_node
            .and_then(|n| n.attribute("unitCode"))
            .filter(|s| !s.is_empty())
            .unwrap_or("Stk")
            .to_string();
        let unit_p = parse_amount_cents(
            find_text(
                li,
                &[
                    "SpecifiedLineTradeAgreement",
                    "NetPriceProductTradePrice",
                    "ChargeAmount",
                ],
            )
            .as_deref(),
        );
        let line_net = parse_amount_cents(
            find_text(
                li,
                &[
                    "SpecifiedLineTradeSettlement",
                    "SpecifiedTradeSettlementLineMonetarySummation",
                    "LineTotalAmount",
                ],
            )
            .as_deref(),
        );
        let line_rate = parse_number(
            find_text(
                li,
                &[
                    "SpecifiedLineTradeSettlement",
                    "ApplicableTradeTax",
                    "RateApplicablePercent",
                ],
            )
            .as_deref(),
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

    let fmt_tag = if profile == "XRECHNUNG" {
        "xrechnung_cii"
    } else {
        "zugferd_cii"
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
