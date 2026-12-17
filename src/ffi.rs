// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::ffi::{c_char, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::slice;

use serde::Serialize;

use crate::{check_iban_mod97, validate_hybrid_pdf, validate_xml, Ampel, ValidationError};

#[derive(Serialize)]
struct ErrorEnvelope<'a> {
    ok: bool,
    ampel: Ampel,
    error: &'a ValidationError,
}

fn to_c_string(json: String) -> *mut c_char {
    // JSON strings cannot contain interior NUL bytes, but sanitize defensively
    let sanitized = if json.as_bytes().contains(&0) {
        json.replace('\0', "")
    } else {
        json
    };
    match CString::new(sanitized) {
        Ok(cs) => cs.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

fn error_json(err: &ValidationError) -> *mut c_char {
    let env = ErrorEnvelope {
        ok: false,
        ampel: Ampel::Red,
        error: err,
    };
    let json = serde_json::to_string(&env)
        .unwrap_or_else(|_| r#"{"ok":false,"ampel":"red","error":{"error_code":"SerializationError","message":"failed to serialize error"}}"#.to_string());
    to_c_string(json)
}

fn panic_json() -> *mut c_char {
    to_c_string(
        r#"{"ok":false,"ampel":"red","error":{"error_code":"InternalPanic","message":"internal panic caught at FFI boundary"}}"#
            .to_string(),
    )
}

/// Validate a standalone E-Rechnung XML payload (ZUGFeRD/Factur-X CII or XRechnung/PEPPOL UBL 2.1).
///
/// Returns a newly allocated UTF-8 JSON string owned by the caller.
/// The caller MUST free the returned pointer with `klaracase_erechnung_free_string`.
///
/// # Safety
/// `xml_ptr` must be valid for reads of `xml_len` bytes, or null when `xml_len == 0`.
#[no_mangle]
pub unsafe extern "C" fn klaracase_erechnung_validate_json(
    xml_ptr: *const u8,
    xml_len: usize,
) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| {
        if xml_ptr.is_null() || xml_len == 0 {
            return error_json(&ValidationError::EmptyInput);
        }
        if xml_len > isize::MAX as usize {
            return error_json(&ValidationError::PayloadTooLarge {
                actual_bytes: xml_len,
                max_bytes: crate::MAX_XML_BYTES,
            });
        }
        let xml_bytes = unsafe { slice::from_raw_parts(xml_ptr, xml_len) };
        match validate_xml(xml_bytes) {
            Ok(report) => match serde_json::to_string(&report) {
                Ok(json) => to_c_string(json),
                Err(_) => panic_json(),
            },
            Err(err) => error_json(&err),
        }
    }));
    res.unwrap_or_else(|_| panic_json())
}

/// Validate a hybrid ZUGFeRD/Factur-X PDF and optionally cross-check against its visual text layer.
///
/// Pass `visual_text_ptr = NULL` (or `visual_text_len = 0`) to use the built-in pure-Rust PDF text fallback.
/// Returns a newly allocated UTF-8 JSON string owned by the caller.
/// The caller MUST free the returned pointer with `klaracase_erechnung_free_string`.
///
/// # Safety
/// `pdf_ptr` must be valid for `pdf_len` bytes. If `visual_text_ptr` is non-null and `visual_text_len > 0`,
/// it must be valid for `visual_text_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn klaracase_erechnung_validate_hybrid_pdf_json(
    pdf_ptr: *const u8,
    pdf_len: usize,
    visual_text_ptr: *const u8,
    visual_text_len: usize,
) -> *mut c_char {
    let res = catch_unwind(AssertUnwindSafe(|| {
        if pdf_ptr.is_null() || pdf_len == 0 {
            return error_json(&ValidationError::EmptyInput);
        }
        if pdf_len > isize::MAX as usize {
            return error_json(&ValidationError::PayloadTooLarge {
                actual_bytes: pdf_len,
                max_bytes: crate::pdf::MAX_PDF_BYTES,
            });
        }
        let pdf_bytes = unsafe { slice::from_raw_parts(pdf_ptr, pdf_len) };
        let visual_owned: Option<String> = if !visual_text_ptr.is_null() && visual_text_len > 0 {
            if visual_text_len > isize::MAX as usize {
                return error_json(&ValidationError::PayloadTooLarge {
                    actual_bytes: visual_text_len,
                    max_bytes: crate::MAX_XML_BYTES,
                });
            }
            let vbytes = unsafe { slice::from_raw_parts(visual_text_ptr, visual_text_len) };
            Some(String::from_utf8_lossy(vbytes).into_owned())
        } else {
            None
        };
        match validate_hybrid_pdf(pdf_bytes, visual_owned.as_deref()) {
            Ok(report) => match serde_json::to_string(&report) {
                Ok(json) => to_c_string(json),
                Err(_) => panic_json(),
            },
            Err(err) => error_json(&err),
        }
    }));
    res.unwrap_or_else(|_| panic_json())
}

/// Validate an IBAN string using ISO 13616 Mod-97 checksum rules.
///
/// # Safety
/// `iban_ptr` must be valid for reads of `iban_len` bytes, or null when `iban_len == 0`.
#[no_mangle]
pub unsafe extern "C" fn klaracase_erechnung_check_iban_mod97(
    iban_ptr: *const u8,
    iban_len: usize,
) -> bool {
    let res = catch_unwind(AssertUnwindSafe(|| {
        if iban_ptr.is_null() || iban_len == 0 || iban_len > isize::MAX as usize {
            return false;
        }
        let bytes = unsafe { slice::from_raw_parts(iban_ptr, iban_len) };
        match std::str::from_utf8(bytes) {
            Ok(s) => check_iban_mod97(s),
            Err(_) => false,
        }
    }));
    res.unwrap_or(false)
}

/// Free a string previously returned by `klaracase_erechnung_validate_json` or
/// `klaracase_erechnung_validate_hybrid_pdf_json`. Passing NULL is a safe no-op.
///
/// # Safety
/// `ptr` must either be null or a pointer previously returned by this library and not yet freed.
#[no_mangle]
pub unsafe extern "C" fn klaracase_erechnung_free_string(ptr: *mut c_char) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !ptr.is_null() {
            unsafe {
                drop(CString::from_raw(ptr));
            }
        }
    }));
}
