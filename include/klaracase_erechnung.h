// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

#ifndef KLARACASE_ERECHNUNG_H
#define KLARACASE_ERECHNUNG_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Validate a standalone German E-Rechnung XML payload (ZUGFeRD 2.x / Factur-X CII
 * or XRechnung / PEPPOL BIS 3.0 UBL 2.1 Invoice / CreditNote).
 *
 * Returns a heap-allocated, NUL-terminated UTF-8 JSON string containing either
 * an ErechnungReport or an error envelope. The caller MUST release the returned
 * pointer by calling klaracase_erechnung_free_string().
 */
char *klaracase_erechnung_validate_json(const uint8_t *xml_ptr, size_t xml_len);

/**
 * Validate a hybrid ZUGFeRD / Factur-X PDF with an embedded XML attachment and
 * run the XML-vs-PDF consistency check against the visual PDF text layer.
 *
 * Pass visual_text_ptr = NULL (or visual_text_len = 0) to use the built-in
 * pure-Rust PDF content-stream text extractor fallback.
 *
 * Returns a heap-allocated, NUL-terminated UTF-8 JSON string. The caller MUST
 * release the returned pointer by calling klaracase_erechnung_free_string().
 */
char *klaracase_erechnung_validate_hybrid_pdf_json(
    const uint8_t *pdf_ptr,
    size_t pdf_len,
    const uint8_t *visual_text_ptr,
    size_t visual_text_len
);

/**
 * Validate an IBAN string using ISO 13616 Mod-97 checksum rules (and 22-char DE length).
 */
bool klaracase_erechnung_check_iban_mod97(const uint8_t *iban_ptr, size_t iban_len);

/**
 * Free a string returned by klaracase_erechnung_validate_json or
 * klaracase_erechnung_validate_hybrid_pdf_json. Passing NULL is a safe no-op.
 */
void klaracase_erechnung_free_string(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* KLARACASE_ERECHNUNG_H */
