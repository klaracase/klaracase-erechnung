// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::collections::BTreeMap;
use std::io::Read;
use std::sync::OnceLock;

use flate2::read::ZlibDecoder;
use regex::bytes::Regex as BytesRegex;

use crate::types::ValidationError;
use crate::xml_security::MAX_XML_BYTES;

/// Maximum accepted PDF input size (50 MB).
pub const MAX_PDF_BYTES: usize = 50_000_000;

/// Maximum decompressed size of a single stream (10 MB + 1 byte) to defeat Flate zip-bombs.
const MAX_DECOMPRESSED_BYTES: usize = MAX_XML_BYTES + 1;

/// Cumulative decompression budget across content streams in fallback visual text extraction (20 MB).
const MAX_TOTAL_FALLBACK_DECOMPRESSED: usize = 20_000_000;

#[derive(Debug, Clone)]
struct PdfObject {
    dict: Vec<u8>,
    stream: Option<Vec<u8>>,
}

/// Extract embedded XML attachments (`factur-x.xml`, `zugferd-invoice.xml`, `xrechnung.xml`, etc.)
/// from a PDF byte buffer in pure Rust (zero C++/PDFium dependency, 100% wasm32-safe).
pub fn extract_embedded_xml_attachments(
    pdf_bytes: &[u8],
) -> Result<Vec<(String, Vec<u8>)>, ValidationError> {
    if pdf_bytes.is_empty() {
        return Err(ValidationError::EmptyInput);
    }
    if pdf_bytes.len() > MAX_PDF_BYTES {
        return Err(ValidationError::PayloadTooLarge {
            actual_bytes: pdf_bytes.len(),
            max_bytes: MAX_PDF_BYTES,
        });
    }
    let header_window = &pdf_bytes[..pdf_bytes.len().min(1024)];
    if !header_window.windows(5).any(|w| w == b"%PDF-") {
        return Err(ValidationError::InvalidPdf(
            "missing %PDF- header".to_string(),
        ));
    }

    let objects = parse_indirect_objects(pdf_bytes);
    let mut filespec_dicts: Vec<Vec<u8>> = Vec::new();

    // Deterministic traversal by sorted object ID (BTreeMap).
    for obj in objects.values() {
        if has_pdf_key(&obj.dict, b"/Filespec") || has_pdf_key(&obj.dict, b"/EF") {
            filespec_dicts.push(obj.dict.clone());
        }
        // Unpack PDF 1.5+ compressed object streams (/Type /ObjStm) for Filespec dicts.
        if is_objstm_dict(&obj.dict) {
            if let Some(ref raw_stream) = obj.stream {
                match decode_stream(&obj.dict, raw_stream, MAX_DECOMPRESSED_BYTES) {
                    Ok(decoded) => {
                        if let Some(first) = parse_direct_int(&obj.dict, b"/First") {
                            if first < decoded.len() {
                                let body = &decoded[first..];
                                if has_pdf_key(body, b"/Filespec") || has_pdf_key(body, b"/EF") {
                                    for slice in split_top_level_dicts(body) {
                                        if has_pdf_key(&slice, b"/Filespec")
                                            || has_pdf_key(&slice, b"/EF")
                                        {
                                            filespec_dicts.push(slice);
                                        }
                                    }
                                }
                            }
                        }
                    }
                    Err(e @ ValidationError::PayloadTooLarge { .. }) => return Err(e),
                    Err(_) => {}
                }
            }
        }
    }

    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut seen_ids: Vec<u32> = Vec::new();

    for dict in &filespec_dicts {
        if let Some((name, target_id)) = extract_filespec_target(dict, &objects) {
            if !name.to_ascii_lowercase().ends_with(".xml") {
                continue;
            }
            if seen_ids.contains(&target_id) {
                continue;
            }
            if let Some(target_obj) = objects.get(&target_id) {
                if let Some(ref raw_stream) = target_obj.stream {
                    match decode_stream(&target_obj.dict, raw_stream, MAX_DECOMPRESSED_BYTES) {
                        Ok(xml_bytes) => {
                            if xml_bytes.len() > MAX_XML_BYTES {
                                return Err(ValidationError::PayloadTooLarge {
                                    actual_bytes: xml_bytes.len(),
                                    max_bytes: MAX_XML_BYTES,
                                });
                            }
                            if !xml_bytes.is_empty() {
                                seen_ids.push(target_id);
                                out.push((name, xml_bytes));
                            }
                        }
                        Err(e @ ValidationError::PayloadTooLarge { .. }) => return Err(e),
                        Err(_) => {}
                    }
                }
            }
        }
    }

    // Fallback: scan top-level /EmbeddedFile streams directly (deterministically by object ID).
    for (&obj_id, obj) in &objects {
        if seen_ids.contains(&obj_id) {
            continue;
        }
        if !has_pdf_key(&obj.dict, b"/EmbeddedFile") {
            continue;
        }
        let Some(ref raw_stream) = obj.stream else {
            continue;
        };
        match decode_stream(&obj.dict, raw_stream, MAX_DECOMPRESSED_BYTES) {
            Ok(bytes) => {
                if bytes.len() > MAX_XML_BYTES {
                    return Err(ValidationError::PayloadTooLarge {
                        actual_bytes: bytes.len(),
                        max_bytes: MAX_XML_BYTES,
                    });
                }
                if !bytes.is_empty() && looks_like_xml(&bytes) {
                    seen_ids.push(obj_id);
                    out.push((format!("embedded_{obj_id}.xml"), bytes));
                }
            }
            Err(e @ ValidationError::PayloadTooLarge { .. }) => return Err(e),
            Err(_) => {}
        }
    }

    Ok(out)
}

/// Pure-Rust visible text extraction from PDF content streams (`BT ... ET`, `Tj`/`TJ`/`Td`/`TD`/`Tm`/`T*`).
/// Used when `validate_hybrid_pdf` is called with `visual_text: None`.
pub fn extract_visual_text_fallback(pdf_bytes: &[u8]) -> Option<String> {
    if pdf_bytes.len() > MAX_PDF_BYTES {
        return None;
    }
    let objects = parse_indirect_objects(pdf_bytes);

    let mut lines: Vec<String> = Vec::new();
    let mut total_decompressed: usize = 0;

    for obj in objects.values() {
        if has_pdf_key(&obj.dict, b"/EmbeddedFile") || is_objstm_dict(&obj.dict) {
            continue;
        }
        let Some(ref raw_stream) = obj.stream else {
            continue;
        };
        let remaining = MAX_TOTAL_FALLBACK_DECOMPRESSED.saturating_sub(total_decompressed);
        if remaining == 0 {
            break;
        }
        let Ok(content) =
            decode_stream(&obj.dict, raw_stream, remaining.min(MAX_DECOMPRESSED_BYTES))
        else {
            continue;
        };
        total_decompressed = total_decompressed.saturating_add(content.len());
        if !contains_bytes(&content, b"BT")
            || (!contains_bytes(&content, b"Tj")
                && !contains_bytes(&content, b"TJ")
                && !contains_bytes(&content, b"'")
                && !contains_bytes(&content, b"\""))
        {
            continue;
        }
        extract_text_operators(&content, &mut lines);
    }

    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn parse_indirect_objects(pdf_bytes: &[u8]) -> BTreeMap<u32, PdfObject> {
    static OBJ_RE: OnceLock<BytesRegex> = OnceLock::new();
    let obj_re = OBJ_RE.get_or_init(|| {
        BytesRegex::new(r"(?m)(?:^|[\r\n\s])(\d+)\s+\d+\s+obj\b").expect("valid obj regex")
    });

    let mut objects = BTreeMap::new();
    let mut pos = 0usize;
    let total = pdf_bytes.len();

    while pos < total {
        let Some(caps) = obj_re.captures(&pdf_bytes[pos..]) else {
            break;
        };
        let full_match = caps.get(0).expect("group 0");
        let id_match = caps.get(1).expect("group 1");
        let obj_id = std::str::from_utf8(id_match.as_bytes())
            .ok()
            .and_then(|s| s.parse::<u32>().ok());
        let body_start = pos + full_match.end();

        let Some(obj_id) = obj_id else {
            pos = body_start;
            continue;
        };

        let rest = &pdf_bytes[body_start..];
        let endobj_rel = find_subsequence(rest, b"endobj");
        let stream_rel = find_stream_keyword(rest);

        match (stream_rel, endobj_rel) {
            (Some((s_kw_start, s_data_start)), Some(e_rel)) if s_kw_start < e_rel => {
                let dict = rest[..s_kw_start].to_vec();
                let direct_len = parse_direct_int(&dict, b"/Length");
                let stream_bytes = if let Some(len) = direct_len {
                    let data_end = s_data_start.saturating_add(len).min(rest.len());
                    let candidate = &rest[s_data_start..data_end];
                    let after = &rest[data_end..rest.len().min(data_end + 32)];
                    if find_subsequence(after, b"endstream").is_some() {
                        pos = body_start + data_end;
                        if let Some(eo) = find_subsequence(&pdf_bytes[pos..], b"endobj") {
                            pos += eo + 6;
                        }
                        candidate.to_vec()
                    } else if let Some(es_rel) =
                        find_subsequence(&rest[s_data_start..], b"endstream")
                    {
                        let s_end =
                            trim_stream_trailing_eol(&rest[s_data_start..s_data_start + es_rel]);
                        pos = body_start + s_data_start + es_rel + 9;
                        s_end.to_vec()
                    } else {
                        pos = body_start + e_rel + 6;
                        Vec::new()
                    }
                } else if let Some(es_rel) = find_subsequence(&rest[s_data_start..], b"endstream") {
                    let s_end =
                        trim_stream_trailing_eol(&rest[s_data_start..s_data_start + es_rel]);
                    pos = body_start + s_data_start + es_rel + 9;
                    s_end.to_vec()
                } else {
                    pos = body_start + e_rel + 6;
                    Vec::new()
                };

                objects.insert(
                    obj_id,
                    PdfObject {
                        dict,
                        stream: Some(stream_bytes),
                    },
                );
            }
            (_, Some(e_rel)) => {
                let dict = rest[..e_rel].to_vec();
                objects.insert(obj_id, PdfObject { dict, stream: None });
                pos = body_start + e_rel + 6;
            }
            _ => {
                break;
            }
        }
    }

    objects
}

fn find_stream_keyword(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 6 <= buf.len() {
        if &buf[i..i + 6] == b"stream" {
            let prev_ok = i == 0 || matches!(buf[i - 1], b'\n' | b'\r' | b' ' | b'\t' | b'>');
            if prev_ok {
                let after = i + 6;
                if after + 1 < buf.len() && buf[after] == b'\r' && buf[after + 1] == b'\n' {
                    return Some((i, after + 2));
                }
                if after < buf.len() && (buf[after] == b'\n' || buf[after] == b'\r') {
                    return Some((i, after + 1));
                }
            }
        }
        i += 1;
    }
    None
}

fn trim_stream_trailing_eol(slice: &[u8]) -> &[u8] {
    if slice.ends_with(b"\r\n") {
        &slice[..slice.len() - 2]
    } else if slice.ends_with(b"\n") || slice.ends_with(b"\r") {
        &slice[..slice.len() - 1]
    } else {
        slice
    }
}

fn decode_stream(dict: &[u8], raw: &[u8], max_bytes: usize) -> Result<Vec<u8>, ValidationError> {
    if has_pdf_key(dict, b"/FlateDecode") {
        let mut decoder = ZlibDecoder::new(raw);
        let mut out = Vec::new();
        let mut limited = (&mut decoder).take(max_bytes as u64);
        limited
            .read_to_end(&mut out)
            .map_err(|e| ValidationError::InvalidPdf(format!("FlateDecode failed: {e}")))?;
        if out.len() >= max_bytes {
            return Err(ValidationError::PayloadTooLarge {
                actual_bytes: out.len(),
                max_bytes: MAX_XML_BYTES,
            });
        }
        Ok(out)
    } else {
        if raw.len() >= max_bytes {
            return Err(ValidationError::PayloadTooLarge {
                actual_bytes: raw.len(),
                max_bytes: MAX_XML_BYTES,
            });
        }
        Ok(raw.to_vec())
    }
}

fn is_objstm_dict(dict: &[u8]) -> bool {
    has_pdf_key(dict, b"/ObjStm")
}

/// Find a PDF name key (e.g. `/Length`, `/EF`, `/Filespec`) with strict PDF name boundary checks
/// so `/Length` never matches `/Length1` and `/F` never matches `/Filespec`.
fn find_pdf_key(buf: &[u8], key: &[u8]) -> Option<usize> {
    let mut from = 0usize;
    while let Some(rel) = find_subsequence(&buf[from..], key) {
        let idx = from + rel;
        let after = idx + key.len();
        let right_ok = after >= buf.len() || is_pdf_delimiter_or_ws(buf[after]);
        if right_ok {
            return Some(idx);
        }
        from = after;
    }
    None
}

fn has_pdf_key(buf: &[u8], key: &[u8]) -> bool {
    find_pdf_key(buf, key).is_some()
}

fn is_pdf_delimiter_or_ws(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn parse_direct_int(dict: &[u8], key: &[u8]) -> Option<usize> {
    let idx = find_pdf_key(dict, key)?;
    let mut p = idx + key.len();
    while p < dict.len() && dict[p].is_ascii_whitespace() {
        p += 1;
    }
    let start = p;
    while p < dict.len() && dict[p].is_ascii_digit() {
        p += 1;
    }
    if p == start {
        return None;
    }
    // Reject indirect reference like `/Length 12 0 R`
    let mut look = p;
    while look < dict.len() && dict[look].is_ascii_whitespace() {
        look += 1;
    }
    if look < dict.len() && dict[look].is_ascii_digit() {
        let mut look2 = look;
        while look2 < dict.len() && dict[look2].is_ascii_digit() {
            look2 += 1;
        }
        while look2 < dict.len() && dict[look2].is_ascii_whitespace() {
            look2 += 1;
        }
        if look2 < dict.len() && dict[look2] == b'R' {
            return None;
        }
    }
    std::str::from_utf8(&dict[start..p]).ok()?.parse().ok()
}

fn extract_filespec_target(
    dict: &[u8],
    objects: &BTreeMap<u32, PdfObject>,
) -> Option<(String, u32)> {
    let ef_idx = find_pdf_key(dict, b"/EF")?;
    let mut p = ef_idx + 3;
    while p < dict.len() && dict[p].is_ascii_whitespace() {
        p += 1;
    }

    let (ef_inner, after_ef_slice): (&[u8], &[u8]) =
        if p + 1 < dict.len() && dict[p] == b'<' && dict[p + 1] == b'<' {
            let ef_sub = &dict[p + 2..];
            let ef_dict_end = find_subsequence(ef_sub, b">>")?;
            (&ef_sub[..ef_dict_end], &ef_sub[ef_dict_end + 2..])
        } else if let Some((ef_obj_id, consumed)) = parse_indirect_ref(&dict[p..]) {
            // Indirect `/EF 8 0 R` reference
            let ef_obj = objects.get(&ef_obj_id)?;
            (&ef_obj.dict, &dict[p + consumed..])
        } else {
            return None;
        };

    let target_id = extract_indirect_ref_for_key(ef_inner, b"/UF")
        .or_else(|| extract_indirect_ref_for_key(ef_inner, b"/F"))?;

    let before_ef = &dict[..ef_idx];
    let name = extract_pdf_string_for_key(before_ef, b"/UF")
        .or_else(|| extract_pdf_string_for_key(after_ef_slice, b"/UF"))
        .or_else(|| extract_pdf_string_for_key(before_ef, b"/F"))
        .or_else(|| extract_pdf_string_for_key(after_ef_slice, b"/F"))?;

    Some((name, target_id))
}

fn parse_indirect_ref(buf: &[u8]) -> Option<(u32, usize)> {
    let mut p = 0;
    while p < buf.len() && buf[p].is_ascii_whitespace() {
        p += 1;
    }
    let id_start = p;
    while p < buf.len() && buf[p].is_ascii_digit() {
        p += 1;
    }
    if p == id_start {
        return None;
    }
    let id: u32 = std::str::from_utf8(&buf[id_start..p]).ok()?.parse().ok()?;
    while p < buf.len() && buf[p].is_ascii_whitespace() {
        p += 1;
    }
    let gen_start = p;
    while p < buf.len() && buf[p].is_ascii_digit() {
        p += 1;
    }
    if p == gen_start {
        return None;
    }
    while p < buf.len() && buf[p].is_ascii_whitespace() {
        p += 1;
    }
    if p < buf.len() && buf[p] == b'R' {
        Some((id, p + 1))
    } else {
        None
    }
}

fn extract_indirect_ref_for_key(buf: &[u8], key: &[u8]) -> Option<u32> {
    let idx = find_pdf_key(buf, key)?;
    let (id, _) = parse_indirect_ref(&buf[idx + key.len()..])?;
    Some(id)
}

fn extract_pdf_string_for_key(buf: &[u8], key: &[u8]) -> Option<String> {
    let mut search_from = 0usize;
    while let Some(rel) = find_pdf_key(&buf[search_from..], key) {
        let idx = search_from + rel;
        let after_key = idx + key.len();
        let mut p = after_key;
        while p < buf.len() && buf[p].is_ascii_whitespace() {
            p += 1;
        }
        if p >= buf.len() {
            return None;
        }
        if buf[p] == b'(' {
            let (raw, _) = parse_pdf_literal_string(&buf[p..])?;
            return Some(decode_pdf_text_string(&raw));
        }
        if buf[p] == b'<' && p + 1 < buf.len() && buf[p + 1] != b'<' {
            let end = buf[p + 1..].iter().position(|&b| b == b'>')?;
            let hex = &buf[p + 1..p + 1 + end];
            let raw = decode_hex_bytes(hex);
            return Some(decode_pdf_text_string(&raw));
        }
        search_from = after_key;
    }
    None
}

fn parse_pdf_literal_string(buf: &[u8]) -> Option<(Vec<u8>, usize)> {
    if buf.first() != Some(&b'(') {
        return None;
    }
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < buf.len() {
        let b = buf[i];
        if b == b'\\' && i + 1 < buf.len() {
            let next = buf[i + 1];
            match next {
                b'n' => out.push(b'\n'),
                b'r' => out.push(b'\r'),
                b't' => out.push(b'\t'),
                b'b' => out.push(0x08),
                b'f' => out.push(0x0C),
                b'(' | b')' | b'\\' => out.push(next),
                b'\r' | b'\n' => {
                    if next == b'\r' && i + 2 < buf.len() && buf[i + 2] == b'\n' {
                        i += 1;
                    }
                }
                b'0'..=b'7' => {
                    let mut val = u32::from(next - b'0');
                    let mut consumed = 1;
                    while consumed < 3 && i + 1 + consumed < buf.len() {
                        let d = buf[i + 1 + consumed];
                        if (b'0'..=b'7').contains(&d) {
                            val = (val << 3) + u32::from(d - b'0');
                            consumed += 1;
                        } else {
                            break;
                        }
                    }
                    out.push((val & 0xFF) as u8);
                    i += consumed - 1;
                }
                _ => out.push(next),
            }
            i += 2;
            continue;
        }
        if b == b'(' {
            if depth > 0 {
                out.push(b);
            }
            depth += 1;
        } else if b == b')' {
            depth -= 1;
            if depth == 0 {
                return Some((out, i + 1));
            }
            out.push(b);
        } else {
            out.push(b);
        }
        i += 1;
    }
    None
}

fn decode_hex_bytes(hex: &[u8]) -> Vec<u8> {
    let digits: Vec<u8> = hex
        .iter()
        .copied()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity(digits.len().div_ceil(2));
    let mut i = 0;
    while i < digits.len() {
        let hi = hex_nibble(digits[i]).unwrap_or(0);
        let lo = if i + 1 < digits.len() {
            hex_nibble(digits[i + 1]).unwrap_or(0)
        } else {
            0
        };
        out.push((hi << 4) | lo);
        i += 2;
    }
    out
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_pdf_text_string(raw: &[u8]) -> String {
    // UTF-16BE with BOM
    if raw.len() >= 2 && raw[0] == 0xFE && raw[1] == 0xFF {
        let u16s: Vec<u16> = raw[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&u16s);
    }
    // UTF-8 if valid and contains no WinAnsi-only Euro byte 0x80
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    // WinAnsi / Windows-1252 fallback (0x80 -> Euro sign €)
    raw.iter()
        .map(|&b| match b {
            0x80 => '€',
            0x84 => '„',
            0x93 => '“',
            0x94 => '”',
            0x96 => '\u{2013}',
            0x97 => '\u{2014}',
            _ => char::from(b),
        })
        .collect()
}

/// Split top-level `<< ... >>` dictionaries while skipping `(...)` literal strings
/// and clamping depth to prevent negative depth on malformed input.
fn split_top_level_dicts(buf: &[u8]) -> Vec<Vec<u8>> {
    let mut dicts = Vec::new();
    let mut i = 0;
    let mut depth = 0usize;
    let mut start = None;
    while i < buf.len() {
        if buf[i] == b'(' {
            if let Some((_, consumed)) = parse_pdf_literal_string(&buf[i..]) {
                i += consumed;
                continue;
            }
        }
        if i + 1 < buf.len() && buf[i] == b'<' && buf[i + 1] == b'<' {
            if depth == 0 {
                start = Some(i);
            }
            depth = depth.saturating_add(1);
            i += 2;
            continue;
        }
        if i + 1 < buf.len() && buf[i] == b'>' && buf[i + 1] == b'>' {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                if let Some(s) = start.take() {
                    dicts.push(buf[s..i + 2].to_vec());
                }
            }
            i += 2;
            continue;
        }
        i += 1;
    }
    dicts
}

fn looks_like_xml(bytes: &[u8]) -> bool {
    let trimmed = bytes
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .map(|i| &bytes[i..])
        .unwrap_or(&[]);
    let trimmed = trimmed.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(trimmed);
    trimmed.starts_with(b"<?xml")
        || trimmed.starts_with(b"<!--")
        || trimmed.starts_with(b"<rsm:")
        || trimmed.starts_with(b"<ubl:")
        || trimmed.starts_with(b"<CrossIndustryInvoice")
        || trimmed.starts_with(b"<Invoice")
        || trimmed.starts_with(b"<CreditNote")
}

/// Extract text lines from PDF content streams while preserving field and line boundaries
/// across `Tj`, `TJ`, `Td`, `TD`, `Tm`, `T*`, `'`, `"`, `BT`, and `ET` operators.
fn extract_text_operators(content: &[u8], out_lines: &mut Vec<String>) {
    let mut i = 0usize;
    let mut in_text = false;
    let mut current_line = String::new();
    let mut pending_nums: Vec<f64> = Vec::new();
    let mut pending_str: Option<String> = None;
    let mut pending_array_strs: Option<String> = None;
    let mut last_tm_y: Option<f64> = None;

    let flush_line = |line: &mut String, out: &mut Vec<String>| {
        let trimmed = line.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
        line.clear();
    };

    let push_separated = |line: &mut String, chunk: &str| {
        if chunk.is_empty() {
            return;
        }
        if !line.is_empty()
            && !line.ends_with(char::is_whitespace)
            && !chunk.starts_with(char::is_whitespace)
        {
            line.push(' ');
        }
        line.push_str(chunk);
    };

    while i < content.len() {
        let b = content[i];

        // Skip whitespace
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // Skip PDF comment until EOL
        if b == b'%' {
            while i < content.len() && content[i] != b'\n' && content[i] != b'\r' {
                i += 1;
            }
            continue;
        }

        // Literal string (...)
        if b == b'(' {
            if let Some((raw, consumed)) = parse_pdf_literal_string(&content[i..]) {
                if in_text {
                    pending_str = Some(decode_pdf_text_string(&raw));
                }
                i += consumed;
                continue;
            }
            i += 1;
            continue;
        }

        // Array [...] (for TJ operator)
        if b == b'[' {
            i += 1;
            let mut arr_text = String::new();
            while i < content.len() && content[i] != b']' {
                if content[i] == b'(' {
                    if let Some((raw, consumed)) = parse_pdf_literal_string(&content[i..]) {
                        arr_text.push_str(&decode_pdf_text_string(&raw));
                        i += consumed;
                        continue;
                    }
                } else if content[i] == b'<' && i + 1 < content.len() && content[i + 1] != b'<' {
                    if let Some(end) = content[i + 1..].iter().position(|&c| c == b'>') {
                        let raw = decode_hex_bytes(&content[i + 1..i + 1 + end]);
                        arr_text.push_str(&decode_pdf_text_string(&raw));
                        i += end + 2;
                        continue;
                    }
                } else if content[i] == b'-' || content[i].is_ascii_digit() {
                    let start = i;
                    i += 1;
                    while i < content.len() && (content[i].is_ascii_digit() || content[i] == b'.') {
                        i += 1;
                    }
                    if let Ok(kern) = std::str::from_utf8(&content[start..i])
                        .unwrap_or("")
                        .parse::<f64>()
                    {
                        // Large negative TJ adjustment represents a word space
                        if kern <= -180.0 && !arr_text.is_empty() && !arr_text.ends_with(' ') {
                            arr_text.push(' ');
                        }
                    }
                    continue;
                }
                i += 1;
            }
            if i < content.len() && content[i] == b']' {
                i += 1;
            }
            if in_text {
                pending_array_strs = Some(arr_text);
            }
            continue;
        }

        // Hex string <...> (skip << >> dicts)
        if b == b'<' {
            if i + 1 < content.len() && content[i + 1] == b'<' {
                i += 2;
                continue;
            }
            if let Some(end) = content[i + 1..].iter().position(|&c| c == b'>') {
                if in_text {
                    let raw = decode_hex_bytes(&content[i + 1..i + 1 + end]);
                    pending_str = Some(decode_pdf_text_string(&raw));
                }
                i += end + 2;
                continue;
            }
            i += 1;
            continue;
        }

        // Name /Foo
        if b == b'/' {
            i += 1;
            while i < content.len() && !is_pdf_delimiter_or_ws(content[i]) {
                i += 1;
            }
            continue;
        }

        // Single-char text show operators: ' and "
        if b == b'\'' || b == b'"' {
            if in_text {
                flush_line(&mut current_line, out_lines);
                if let Some(s) = pending_str.take() {
                    push_separated(&mut current_line, &s);
                }
            }
            pending_nums.clear();
            i += 1;
            continue;
        }

        // Number or operator word
        let start = i;
        while i < content.len() && !is_pdf_delimiter_or_ws(content[i]) {
            i += 1;
        }
        if i == start {
            i += 1;
            continue;
        }
        let tok = &content[start..i];

        if let Ok(s) = std::str::from_utf8(tok) {
            if let Ok(num) = s.parse::<f64>() {
                if pending_nums.len() < 8 {
                    pending_nums.push(num);
                }
                continue;
            }
        }

        match tok {
            b"BT" => {
                in_text = true;
                last_tm_y = None;
                pending_nums.clear();
                pending_str = None;
                pending_array_strs = None;
            }
            b"ET" => {
                flush_line(&mut current_line, out_lines);
                in_text = false;
                last_tm_y = None;
                pending_nums.clear();
                pending_str = None;
                pending_array_strs = None;
            }
            b"Tj" => {
                if in_text {
                    if let Some(s) = pending_str.take() {
                        push_separated(&mut current_line, &s);
                    }
                }
                pending_nums.clear();
            }
            b"TJ" => {
                if in_text {
                    if let Some(s) = pending_array_strs.take() {
                        push_separated(&mut current_line, &s);
                    }
                }
                pending_nums.clear();
            }
            b"T*" => {
                if in_text {
                    flush_line(&mut current_line, out_lines);
                }
                pending_nums.clear();
            }
            b"Td" | b"TD" => {
                if in_text && pending_nums.len() >= 2 {
                    let ty = pending_nums[pending_nums.len() - 1];
                    if ty.abs() > 0.5 {
                        flush_line(&mut current_line, out_lines);
                    } else if !current_line.is_empty() && !current_line.ends_with(' ') {
                        current_line.push(' ');
                    }
                }
                pending_nums.clear();
            }
            b"Tm" => {
                if in_text && pending_nums.len() >= 6 {
                    let y = pending_nums[pending_nums.len() - 1];
                    if let Some(prev_y) = last_tm_y {
                        if (y - prev_y).abs() > 0.5 {
                            flush_line(&mut current_line, out_lines);
                        } else if !current_line.is_empty() && !current_line.ends_with(' ') {
                            current_line.push(' ');
                        }
                    }
                    last_tm_y = Some(y);
                }
                pending_nums.clear();
            }
            _ => {
                pending_nums.clear();
            }
        }
    }

    flush_line(&mut current_line, out_lines);
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    find_subsequence(haystack, needle).is_some()
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}
