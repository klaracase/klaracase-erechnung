// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

//! klaracase-erechnung: Deterministic German E-Rechnung Engine (Rust Core).
//!
//! 100% deterministic, zero-external-runtime native Rust, C-ABI, and WebAssembly engine:
//! - ZUGFeRD 2.x / Factur-X / XRechnung CII (`CrossIndustryInvoice`)
//! - XRechnung / PEPPOL BIS 3.0 UBL 2.1 (`Invoice` & `CreditNote`)
//! - Exact base-10 `rust_decimal` (`MidpointAwayFromZero` half-up rounding) money math
//! - XXE / DOCTYPE / ENTITY & >10 MB payload rejection before parsing
//! - EN 16931 deterministic 8-rule core screening (BT-1, BT-2, BT-27, BR-CO-15, BR-CO-13, BR-CO-10, BT-84, informational BR-DE-15)
//! - Hybrid PDF embedded XML extraction + 8-field XML-vs-PDF consistency check (BMF 15.10.2024, Rn. 31-32)

pub mod cii;
pub(crate) mod cmap;
pub mod crosscheck;
#[cfg(not(target_arch = "wasm32"))]
pub mod ffi;
pub mod iban;
pub mod money;
pub mod pdf;
pub mod types;
pub mod ubl;
pub mod validate;
pub mod xml_security;

#[cfg(feature = "wasm")]
pub mod wasm;

pub use iban::check_iban_mod97;
pub use types::{
    Ampel, DecimalNumber, ErechnungInvoice, ErechnungReport, LineItem, ValidationError,
    VatBreakdownRow,
};
pub use xml_security::MAX_XML_BYTES;

use cii::parse_cii_root;
use crosscheck::crosscheck_xml_with_visual_text;
use pdf::{extract_embedded_xml_attachments, extract_visual_text_fallback};
use ubl::parse_ubl_root;
use validate::validate_invoice;
use xml_security::safe_parse_xml;

/// Parse and validate a standalone E-Rechnung XML payload (CII or UBL 2.1).
pub fn validate_xml(xml_bytes: &[u8]) -> Result<ErechnungReport, ValidationError> {
    let invoice = parse_erechnung_xml(xml_bytes)?;
    let (errors, warnings, info) = validate_invoice(&invoice);
    Ok(ErechnungReport::from_parts(
        invoice,
        errors,
        warnings,
        info,
        Vec::new(),
        Vec::new(),
        None,
        false,
    ))
}

/// Extract embedded E-Rechnung XML from a hybrid PDF, run EN 16931 core screening, and perform
/// the XML-vs-PDF consistency check against `visual_text` (or the pure-Rust PDF text fallback).
pub fn validate_hybrid_pdf(
    pdf_bytes: &[u8],
    visual_text: Option<&str>,
) -> Result<ErechnungReport, ValidationError> {
    let attachments = extract_embedded_xml_attachments(pdf_bytes)?;
    if attachments.is_empty() {
        return Err(ValidationError::NoEmbeddedXmlFound);
    }

    let mut last_err: Option<ValidationError> = None;
    for (att_name, xml_bytes) in attachments {
        match parse_erechnung_xml(&xml_bytes) {
            Ok(invoice) => {
                let (errors, warnings, info) = validate_invoice(&invoice);
                let fallback_text;
                let effective_visual: Option<&str> = match visual_text {
                    Some(t) if !t.trim().is_empty() => Some(t),
                    _ => {
                        fallback_text = extract_visual_text_fallback(pdf_bytes);
                        fallback_text.as_deref()
                    }
                };

                let (visual_warnings, tamper_flags, checked) = match effective_visual {
                    Some(vtext) => {
                        let cc = crosscheck_xml_with_visual_text(&invoice, vtext);
                        (cc.warnings, cc.tamper_flags, true)
                    }
                    None => (Vec::new(), Vec::new(), false),
                };

                return Ok(ErechnungReport::from_parts(
                    invoice,
                    errors,
                    warnings,
                    info,
                    visual_warnings,
                    tamper_flags,
                    Some(att_name),
                    checked,
                ));
            }
            Err(e) => {
                last_err = Some(e);
            }
        }
    }

    Err(last_err.unwrap_or(ValidationError::NoEmbeddedXmlFound))
}

/// Auto-detect and parse any EN 16931 German E-Rechnung XML (CII or UBL 2.1).
pub fn parse_erechnung_xml(xml_bytes: &[u8]) -> Result<ErechnungInvoice, ValidationError> {
    let doc = safe_parse_xml(xml_bytes)?;
    let root = doc.root_element();
    match root.tag_name().name() {
        "CrossIndustryInvoice" => parse_cii_root(root),
        "Invoice" | "CreditNote" => parse_ubl_root(root),
        _ => Err(ValidationError::UnsupportedFormat),
    }
}
