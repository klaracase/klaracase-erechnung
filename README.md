# klaracase-erechnung

**[Live Browser Checker (Zero Upload)](https://demo.klaracase.de/erechnung)** | **[Why XML-vs-PDF Consistency Matters](#why-xml-vs-pdf-consistency-matters)** | **[Quickstarts](#quickstarts)** | **[Validation Rules & Scope](#what-it-validates)** | **[Samples](#synthetic-test-samples)** | **[Dual Licensing](#licensing)**

A deterministic, pure-Rust German E-Rechnung engine (`<2 ms` native, compact WebAssembly bundle, zero C/C++, Java, or Python runtime dependencies). It parses **ZUGFeRD 2.x / Factur-X (CII)** and **XRechnung / PEPPOL BIS 3.0 (UBL 2.1)** invoices, runs a fast **8-rule EN 16931 core screening**, and performs an **8-field XML-vs-PDF consistency check** on hybrid ZUGFeRD PDFs.

## Highlights

- **Both German E-Rechnung syntaxes:** UN/CEFACT Cross-Industry Invoice (`CrossIndustryInvoice` for ZUGFeRD 2.x, Factur-X, and XRechnung CII) and OASIS UBL 2.1 (`Invoice` and `CreditNote` for XRechnung 3.0 and PEPPOL BIS 3.0).
- **8-Field Hybrid XML-vs-PDF Consistency Check:** Extracts embedded `factur-x.xml` / `zugferd-invoice.xml` / `xrechnung.xml` directly from PDF bytes in pure Rust (including FlateDecode streams, indirect `/EF` references, and PDF 1.5+ `/ObjStm` object streams) and checks the legally binding XML against the visible PDF text layer across **IBAN**, **gross total**, **net total**, **VAT total**, **currency**, **invoice number**, **issue date**, and **seller USt-IdNr.**
- **Anti-False-Green Verdict (`ampel`):** Returns `red` on EN 16931 core errors, `amber` on EN 16931 warnings or any XML-vs-PDF consistency discrepancy, and `green` when XML screening and visual consistency checks pass cleanly (informational notes in `info`, such as missing `BT-10` on B2B XRechnung, leave `ampel` at `green`).
- **Hardened Security:** Rejects `<!DOCTYPE` and `<!ENTITY` declarations (XXE / Billion Laughs) and payloads exceeding `10 MB` (including FlateDecode zip-bombs inside PDFs) before XML parsing begins.
- **Exact Base-10 Money Arithmetic:** Uses `rust_decimal` (`MidpointAwayFromZero` half-up rounding) to integer cents with zero IEEE-754 floating-point drift, plus ISO 13616 Mod-97 IBAN verification.
- **Four Integration Targets from One Core:** Rust library crate, standalone CLI binary, panic-safe C-ABI (`include/klaracase_erechnung.h`), and browser WebAssembly (`wasm-bindgen`).

## Try It in Your Browser (Zero Upload)

Validate any ZUGFeRD PDF or XRechnung XML locally inside your browser with zero server uploads at **[demo.klaracase.de/erechnung](https://demo.klaracase.de/erechnung)**.

Need to process scanned paper invoices, smartphone photos, or plain non-hybrid PDFs that have no embedded XML? Pair this deterministic validator with our open-weights offline OCR model: **[klaracase/beleg-ocr](https://github.com/klaracase/beleg-ocr)** ([Hugging Face: `klaracase/beleg-ocr-0.8b`](https://huggingface.co/klaracase/beleg-ocr-0.8b)).

## Why XML-vs-PDF Consistency Matters

A hybrid ZUGFeRD / Factur-X PDF contains two separate layers:

1. **The visual PDF page** that accounting staff open, check, and approve.
2. **The embedded `factur-x.xml` attachment** that an ERP or accounting system parses for booking and payment execution.

Under German VAT guidance (**BMF 15.10.2024, Rn. 31-32**), whenever the embedded XML and the visual PDF layer of a hybrid E-Rechnung diverge from 2025 onward, **the structured XML part alone governs VAT and input-tax deduction (§ 14 UStG)** while human reviewers typically see only the rendered PDF.

Standard EN 16931 validators check only the XML layer. If a broken billing template or XML-only manipulation leaves the familiar vendor IBAN on the visible PDF page (`DE89 3704 0044 0532 0130 00`) while placing a different, Mod-97-valid IBAN inside `factur-x.xml` (`DE44 5001 0517 5407 3249 31`), standard XML validators report **GREEN** and an automated ERP pays the wrong account.

**Scope and limitations of the XML-vs-PDF consistency check:**

- **What it detects:** Discrepancies between the embedded XML payload and the visible PDF text layer (template generation bugs or XML-only tampering) across IBAN, gross/net/VAT totals, currency, invoice number, issue date, and seller USt-IdNr.
- **What it cannot detect:** A forged or manipulated invoice where both the visible PDF page and the embedded XML were modified identically. Defending against synchronized forgery requires verifying bank details against trusted vendor master data.
- **Legitimate visual/attachment differences (BMF 15.10.2026, Rn. 4 & 14):** Complex invoice types such as construction final invoices (*Schlussrechnungen* with prior prepayments / *Abschlagsrechnungen*) or supporting schedules can legitimately show additional context or structured attachment differences. Treat `amber` consistency findings as review prompts for accounting staff rather than automatic proof of fraud.

Test the consistency check immediately in one command using the committed synthetic sample:

```bash
cargo run --release -- --pdf samples/fake-iban-tampered-zugferd.pdf
```

Output (abbreviated):

```json
{
  "ok": true,
  "ampel": "amber",
  "invoice": {
    "invoice_number": "RE-2026-4812",
    "vendor_name": "Mustermann Werkzeuge GmbH",
    "vendor_ust_id": "DE123456789",
    "vendor_iban": "DE44500105175407324931",
    "total_net_cents": 405042,
    "total_vat_cents": 76958,
    "total_gross_cents": 482000,
    "erechnung_format": "zugferd_cii",
    "erechnung_profile": "EN16931"
  },
  "errors": [],
  "warnings": [],
  "info": [],
  "visual_warnings": [
    "E-Rechnung Sichtprüfung: XML-IBAN weicht von sichtbarer PDF-IBAN ab - Zahlungsempfänger prüfen!"
  ],
  "tamper_flags": ["VISUAL_IBAN_MISMATCH"],
  "attachment_name": "factur-x.xml",
  "visual_crosscheck_performed": true
}
```

Compare with the clean twin invoice (`samples/valid-zugferd-invoice.pdf`), which passes with `"ampel": "green"` and `"tamper_flags": []`.

## What It Validates

> **Core Screening vs. Full KoSIT Schematron:** `klaracase-erechnung` performs a fast, deterministic **8-rule EN 16931 core screening** plus the **8-field XML-vs-PDF consistency check** and pre-parse XML security defense. It is designed for sub-2 ms local/browser intake screening and is **not** a replacement for the full 200+ rule KoSIT XRechnung / EN 16931 Schematron validator when formal Schematron certification is required.

### EN 16931 Core Screening (8 Rules)

| Rule / Check | Code | Behavior |
| --- | --- | --- |
| Mandatory invoice number | `EN16931 BT-1` | Error (`red`) if missing |
| Mandatory issue date | `EN16931 BT-2` | Error (`red`) if missing |
| Mandatory seller name | `EN16931 BT-27` | Error (`red`) if missing |
| Net + VAT == Gross reconciliation | `EN16931 BR-CO-15` | Error (`red`) if deviation > 1 cent |
| VAT breakdown reconciliation | `EN16931 BR-CO-13` | Warning (`amber`) if deviation > 2 cents |
| Line-item sum reconciliation | `EN16931 BR-CO-10` | Warning (`amber`) if deviation > 2 cents |
| ISO 13616 Mod-97 IBAN checksum (incl. 22-char `DE` length) | `EN16931 BT-84` | Error (`red`) if checksum invalid |
| XRechnung Leitweg-ID / BuyerReference (`BMF 15.10.2025, Rn. 35a`) | `XRechnung BR-DE-15` | Informational (`info`, stays `green`): no VAT effect for B2B; required only for B2G public-sector XRechnung |

### Hybrid PDF XML-vs-PDF Consistency Check (8 Fields, BMF 15.10.2024 Rn. 31-32)

| Consistency Check | Machine Flag | Behavior |
| --- | --- | --- |
| XML gross total present in visual PDF text | `VISUAL_GROSS_MISMATCH` | Visual warning (`amber`) |
| XML net total present in visual PDF text | `VISUAL_NET_MISMATCH` | Visual warning (`amber`) |
| XML VAT total present in visual PDF text (when VAT != 0) | `VISUAL_VAT_MISMATCH` | Visual warning (`amber`) |
| XML currency matches dominant visual PDF currency | `VISUAL_CURRENCY_MISMATCH` | Visual warning (`amber`) |
| XML IBAN matches visible PDF vendor IBAN (ignoring SEPA direct-debit lines) | `VISUAL_IBAN_MISMATCH` | Visual warning (`amber`) |
| XML invoice number present in visual PDF text (normalized, length >= 3) | `VISUAL_INVOICE_NUMBER_MISMATCH` | Visual warning (`amber`) |
| XML issue date present in visual PDF text (`DD.MM.YYYY`, `YYYY-MM-DD`, German/English written month) | `VISUAL_DATE_MISMATCH` | Visual warning (`amber`) |
| XML seller USt-IdNr. present in visual PDF text (alphanumeric, ignoring spaces/hyphens) | `VISUAL_UST_ID_MISMATCH` | Visual warning (`amber`) |

### Pre-Parse Security Checks

| Security Check | Error Code | Behavior |
| --- | --- | --- |
| XXE / `<!DOCTYPE` / `<!ENTITY` declarations | `UnsafeXmlDeclaration` | Hard rejection (`red`) before XML parsing |
| `>10 MB` XML payloads and FlateDecode zip-bombs inside PDFs | `PayloadTooLarge` | Hard rejection (`red`) before full decompression/parsing |

## Quickstarts

### 1. CLI

```bash
# Validate a hybrid ZUGFeRD / Factur-X PDF (built-in pure-Rust PDF text fallback)
cargo run --release -- --pdf samples/valid-zugferd-invoice.pdf

# Validate a hybrid PDF using externally extracted PDF text (e.g. from pdf.js or pdftotext)
pdftotext samples/fake-iban-tampered-zugferd.pdf /tmp/page.txt
cargo run --release -- --pdf samples/fake-iban-tampered-zugferd.pdf --visual-text-file /tmp/page.txt

# Validate standalone XRechnung UBL 2.1 or CII XML
cargo run --release -- --xml samples/xrechnung-ubl.xml

# Verify an IBAN checksum (ISO 13616 Mod-97)
cargo run --release -- --check-iban "DE89 3704 0044 0532 0130 00"
```

### 2. Rust Library

```rust
use klaracase_erechnung::{validate_hybrid_pdf, validate_xml, Ampel};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let pdf_bytes = std::fs::read("samples/fake-iban-tampered-zugferd.pdf")?;
    // Pass `None` for the built-in pure-Rust PDF text extractor, or `Some(text)` from your PDF engine.
    let report = validate_hybrid_pdf(&pdf_bytes, None)?;

    assert!(report.ok); // EN 16931 core screening passed
    assert_eq!(report.ampel, Ampel::Amber);
    assert!(report.tamper_flags.contains(&"VISUAL_IBAN_MISMATCH".to_string()));

    let xml_bytes = std::fs::read("samples/xrechnung-ubl.xml")?;
    let xml_report = validate_xml(&xml_bytes)?;
    assert_eq!(xml_report.ampel, Ampel::Green);
    Ok(())
}
```

### 3. C-ABI (`libklaracase_erechnung`)

Build the shared (`libklaracase_erechnung.so` / `.dylib` / `.dll`) and static (`libklaracase_erechnung.a`) libraries:

```bash
cargo build --release --lib
```

Link against [include/klaracase_erechnung.h](include/klaracase_erechnung.h):

```c
#include <stdio.h>
#include "klaracase_erechnung.h"

void inspect_pdf(const uint8_t *pdf_data, size_t pdf_len) {
    char *json = klaracase_erechnung_validate_hybrid_pdf_json(pdf_data, pdf_len, NULL, 0);
    if (json != NULL) {
        puts(json);
        klaracase_erechnung_free_string(json);
    }
}
```

All FFI entrypoints catch panics at the C boundary and return JSON error envelopes instead of unwinding across FFI.

### 4. WebAssembly (`wasm-bindgen`)

Requires the `wasm32-unknown-unknown` target and `wasm-bindgen-cli`:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli
./scripts/build-wasm.sh
```

This emits `pkg/klaracase_erechnung.js`, `pkg/klaracase_erechnung.d.ts`, and `pkg/klaracase_erechnung_bg.wasm` (~958 KiB / 981 KB uncompressed, ~350 KiB gzipped):

```js
import init, {
  validate_hybrid_pdf_json,
  validate_xml_json,
  check_iban_mod97,
} from "./pkg/klaracase_erechnung.js";

await init();

// Pass pdf.js-extracted text as the second argument, or `undefined` to use the Rust fallback
const report = JSON.parse(validate_hybrid_pdf_json(pdfUint8Array, extractedPdfText));
console.log(report.ampel, report.tamper_flags, report.info, report.invoice);

const xmlReport = JSON.parse(validate_xml_json(xmlUint8Array));
console.log(xmlReport.ampel, check_iban_mod97("DE89 3704 0044 0532 0130 00"));
```

## Synthetic Test Samples

All files under [`samples/`](samples/) are 100% synthetic (fictional vendor `Mustermann Werkzeuge GmbH`, fictional buyer `Beispielbau Nord GmbH`, well-known Mod-97 test IBANs) and can be regenerated deterministically with `python3 scripts/generate-samples.py`:

| File | Description | Expected Verdict |
| --- | --- | --- |
| [`samples/fake-iban-tampered-zugferd.pdf`](samples/fake-iban-tampered-zugferd.pdf) | Hybrid ZUGFeRD 2.x PDF showing `DE89 3704 0044 0532 0130 00` visually while embedding `DE44500105175407324931` in `factur-x.xml` | `ok: true`, `ampel: "amber"`, `tamper_flags: ["VISUAL_IBAN_MISMATCH"]` |
| [`samples/valid-zugferd-invoice.pdf`](samples/valid-zugferd-invoice.pdf) | Clean hybrid ZUGFeRD 2.x PDF where all 8 checked fields match between visual PDF and embedded XML | `ok: true`, `ampel: "green"`, `tamper_flags: []` |
| [`samples/xrechnung-ubl.xml`](samples/xrechnung-ubl.xml) | Standalone XRechnung 3.0 UBL 2.1 invoice with Leitweg-ID `04011000-12345-67` | `ok: true`, `ampel: "green"` |

## Licensing

`klaracase-erechnung` is dual-licensed by **SPARQ VENTURES UG (haftungsbeschränkt)**:

| License | Best For | Source Disclosure Obligation | Terms |
| --- | --- | --- | --- |
| **GNU AGPLv3** (`AGPL-3.0-only`) | Open-source projects, research, self-hosted internal use, AGPLv3 applications | Required if distributed or offered over a network (SaaS / API / web service) | [LICENSE](LICENSE) |
| **Commercial OEM License** | Closed-source SaaS, ERP, DMS, scanner, accounting, and enterprise distribution | None (proprietary distribution permitted) | [LICENSE-COMMERCIAL.md](LICENSE-COMMERCIAL.md) |

All Rust crate dependencies are strictly permissive (zero copyleft dependencies), and external pull requests require a signed [Contributor License Agreement (CLA)](CONTRIBUTING.md) so commercial OEM licensing remains legally clean.

For commercial OEM licensing inquiries, visit **[klaracase.de/support](https://klaracase.de/support)** or **[klaracase.de/modelle/beleg-ocr](https://klaracase.de/modelle/beleg-ocr)**.
