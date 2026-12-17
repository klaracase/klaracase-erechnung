// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::{
    check_iban_mod97 as core_check_iban, validate_hybrid_pdf, validate_xml, Ampel, ValidationError,
};

#[derive(Serialize)]
struct WasmErrorEnvelope<'a> {
    ok: bool,
    ampel: Ampel,
    error: &'a ValidationError,
}

fn serialize_err(err: &ValidationError) -> String {
    let env = WasmErrorEnvelope {
        ok: false,
        ampel: Ampel::Red,
        error: err,
    };
    serde_json::to_string(&env)
        .unwrap_or_else(|_| r#"{"ok":false,"ampel":"red","error":{"error_code":"SerializationError","message":"serialization failed"}}"#.to_string())
}

/// Validate a standalone E-Rechnung XML payload and return JSON string.
#[wasm_bindgen]
pub fn validate_xml_json(xml_bytes: &[u8]) -> String {
    match validate_xml(xml_bytes) {
        Ok(report) => serde_json::to_string(&report).unwrap_or_else(|_| {
            r#"{"ok":false,"ampel":"red","error":{"error_code":"SerializationError","message":"serialization failed"}}"#
                .to_string()
        }),
        Err(err) => serialize_err(&err),
    }
}

/// Validate a hybrid ZUGFeRD/Factur-X PDF and cross-check against optional visual text.
#[wasm_bindgen]
pub fn validate_hybrid_pdf_json(pdf_bytes: &[u8], visual_text: Option<String>) -> String {
    match validate_hybrid_pdf(pdf_bytes, visual_text.as_deref()) {
        Ok(report) => serde_json::to_string(&report).unwrap_or_else(|_| {
            r#"{"ok":false,"ampel":"red","error":{"error_code":"SerializationError","message":"serialization failed"}}"#
                .to_string()
        }),
        Err(err) => serialize_err(&err),
    }
}

/// Validate an IBAN string using ISO 13616 Mod-97 checksum rules.
#[wasm_bindgen]
pub fn check_iban_mod97(iban: &str) -> bool {
    core_check_iban(iban)
}
