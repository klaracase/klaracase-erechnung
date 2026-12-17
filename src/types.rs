// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Traffic-light compliance verdict (anti-false-green invariant).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Ampel {
    Green,
    Amber,
    Red,
}

/// Numeric value that serializes as an exact integer when whole (e.g. `19`, `20`)
/// or as a 4-decimal rounded float when fractional (e.g. `1.5`, `7.7`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum DecimalNumber {
    Int(i64),
    Float(f64),
}

impl DecimalNumber {
    pub fn as_f64(self) -> f64 {
        match self {
            Self::Int(v) => v as f64,
            Self::Float(v) => v,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VatBreakdownRow {
    pub rate_pct: DecimalNumber,
    pub category_code: Option<String>,
    pub net_cents: i64,
    pub vat_cents: i64,
    pub gross_cents: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineItem {
    pub position: usize,
    pub description: String,
    pub quantity: DecimalNumber,
    pub unit: String,
    pub unit_price_cents: i64,
    pub vat_rate_pct: DecimalNumber,
    pub net_cents: i64,
}

/// Parsed EN 16931 German E-Rechnung invoice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErechnungInvoice {
    pub doc_type: String,
    pub invoice_number: Option<String>,
    pub issue_date: Option<String>,
    pub due_date: Option<String>,
    pub service_period: Option<String>,
    pub buyer_reference: Option<String>,
    pub currency: String,
    pub vendor_name: Option<String>,
    pub vendor_address: Option<String>,
    pub vendor_ust_id: Option<String>,
    pub vendor_steuernummer: Option<String>,
    pub vendor_iban: Option<String>,
    pub vendor_bic: Option<String>,
    pub customer_name: Option<String>,
    pub customer_address: Option<String>,
    pub reverse_charge: bool,
    pub is_credit_note: bool,
    pub type_code: String,
    pub line_items: Vec<LineItem>,
    pub vat_breakdown: Vec<VatBreakdownRow>,
    pub total_net_cents: i64,
    pub total_vat_cents: i64,
    pub total_gross_cents: i64,
    pub erechnung_format: String,
    pub erechnung_profile: String,
    #[serde(rename = "_source")]
    pub source: String,
}

/// Complete EN 16931 core screening and XML-vs-PDF consistency report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErechnungReport {
    pub ok: bool,
    pub ampel: Ampel,
    pub invoice: ErechnungInvoice,
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub info: Vec<String>,
    pub visual_warnings: Vec<String>,
    pub tamper_flags: Vec<String>,
    pub attachment_name: Option<String>,
    pub visual_crosscheck_performed: bool,
}

impl ErechnungReport {
    /// Construct a report enforcing the anti-false-green invariant:
    /// - Any EN 16931 error -> `Ampel::Red` (`ok = false`)
    /// - Any EN 16931 warning OR any XML-vs-PDF consistency warning -> `Ampel::Amber` (never `Green`)
    /// - Informational notes (`info`, e.g. `BR-DE-15` per BMF 15.10.2025, Rn. 35a) do NOT affect `ok` or `ampel`
    /// - Only clean XML + clean visual check (when applicable) -> `Ampel::Green`
    #[allow(clippy::too_many_arguments)]
    pub fn from_parts(
        invoice: ErechnungInvoice,
        errors: Vec<String>,
        warnings: Vec<String>,
        info: Vec<String>,
        visual_warnings: Vec<String>,
        tamper_flags: Vec<String>,
        attachment_name: Option<String>,
        visual_crosscheck_performed: bool,
    ) -> Self {
        let ok = errors.is_empty();
        let ampel = if !errors.is_empty() {
            Ampel::Red
        } else if !warnings.is_empty() || !visual_warnings.is_empty() || !tamper_flags.is_empty() {
            Ampel::Amber
        } else {
            Ampel::Green
        };
        Self {
            ok,
            ampel,
            invoice,
            errors,
            warnings,
            info,
            visual_warnings,
            tamper_flags,
            attachment_name,
            visual_crosscheck_performed,
        }
    }
}

/// Hard rejection errors returned before or during XML/PDF parsing.
#[derive(Debug, Clone, PartialEq, Eq, Error, Serialize, Deserialize)]
#[serde(tag = "error_code", content = "message")]
pub enum ValidationError {
    #[error("Input payload is empty")]
    EmptyInput,
    #[error("XML payload exceeds maximum allowed size of {max_bytes} bytes (got {actual_bytes})")]
    PayloadTooLarge {
        actual_bytes: usize,
        max_bytes: usize,
    },
    #[error("Unsafe XML rejected: DOCTYPE or ENTITY declaration detected")]
    UnsafeXmlDeclaration,
    #[error("XML is not valid UTF-8: {0}")]
    InvalidUtf8(String),
    #[error("XML parse error: {0}")]
    XmlParseError(String),
    #[error(
        "Unsupported XML format: expected CrossIndustryInvoice (CII) or UBL Invoice/CreditNote"
    )]
    UnsupportedFormat,
    #[error("Missing required structural element in XML: {0}")]
    MissingRequiredElement(String),
    #[error("Invalid PDF input: {0}")]
    InvalidPdf(String),
    #[error("No valid E-Rechnung XML attachment found in PDF")]
    NoEmbeddedXmlFound,
}
