// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::sync::OnceLock;

use flate2::read::ZlibDecoder;
use regex::bytes::Regex as BytesRegex;

use crate::cmap::ToUnicodeCMap;
use crate::types::ValidationError;
use crate::xml_security::MAX_XML_BYTES;

/// Maximum accepted PDF input size (50 MB).
pub const MAX_PDF_BYTES: usize = 50_000_000;

/// Maximum decompressed size of a single stream (10 MB + 1 byte) to defeat Flate zip-bombs.
const MAX_DECOMPRESSED_BYTES: usize = MAX_XML_BYTES + 1;

/// Cumulative decompression budget across content, CMap, and ObjStm streams in visual text fallback (20 MB).
const MAX_TOTAL_FALLBACK_DECOMPRESSED: usize = 20_000_000;

/// Maximum decompressed size of a single `/ToUnicode` CMap stream (2 MB).
const MAX_CMAP_STREAM_BYTES: usize = 2_000_000;

/// Maximum number of objects unpacked from a single `/ObjStm` stream.
const MAX_OBJSTM_ENTRIES: usize = 100_000;

/// Maximum nesting depth for Form XObject `/Do` calls.
const MAX_FORM_DEPTH: usize = 16;

/// Maximum depth when walking `/Pages` -> `/Kids` or `/Parent` chains.
const MAX_PAGE_TREE_DEPTH: usize = 32;

/// Maximum number of pages traversed in visual text fallback.
const MAX_PAGES: usize = 2_000;

/// Maximum `q` / `Q` graphics state stack depth.
const MAX_GSTATE_DEPTH: usize = 64;

#[derive(Debug, Clone)]
struct PdfObject {
    dict: Vec<u8>,
    stream: Option<Vec<u8>>,
    file_offset: usize,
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

    let mut objects = parse_indirect_objects(pdf_bytes);
    let mut objstm_budget = MAX_TOTAL_FALLBACK_DECOMPRESSED;
    let fallback_filespecs = unpack_objstms(&mut objects, &mut objstm_budget, true)?;

    let mut filespec_dicts: Vec<Vec<u8>> = Vec::new();
    // Deterministic traversal by sorted object ID (BTreeMap).
    for obj in objects.values() {
        if has_pdf_key(&obj.dict, b"/Filespec") || has_pdf_key(&obj.dict, b"/EF") {
            filespec_dicts.push(obj.dict.clone());
        }
    }
    filespec_dicts.extend(fallback_filespecs);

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
                    match decode_stream(
                        &target_obj.dict,
                        raw_stream,
                        MAX_DECOMPRESSED_BYTES,
                        Some(&objects),
                    ) {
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
        match decode_stream(&obj.dict, raw_stream, MAX_DECOMPRESSED_BYTES, Some(&objects)) {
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

/// Pure-Rust visible text extraction from PDF content streams (`BT ... ET`, `Tj`/`TJ`/`'`/`"`,
/// `Tf`, `Td`/`TD`/`Tm`/`T*`, `cm`, `q`/`Q`, Form XObjects `/Do`), including full
/// `/Encoding /Identity-H` + Type0 `/ToUnicode` CMap decoding and PDF 1.5+ `/ObjStm` unpacking.
/// Used when `validate_hybrid_pdf` is called with `visual_text: None`.
pub fn extract_visual_text_fallback(pdf_bytes: &[u8]) -> Option<String> {
    if pdf_bytes.is_empty() || pdf_bytes.len() > MAX_PDF_BYTES {
        return None;
    }
    let mut objects = parse_indirect_objects(pdf_bytes);
    let mut caches = ExtractionCaches {
        budget: MAX_TOTAL_FALLBACK_DECOMPRESSED,
        cmaps: BTreeMap::new(),
        fonts: BTreeMap::new(),
    };

    let _ = unpack_objstms(&mut objects, &mut caches.budget, false);

    let pages = collect_page_ids(&objects);
    let mut lines: Vec<String> = Vec::new();

    if !pages.is_empty() {
        for page_id in pages.into_iter().take(MAX_PAGES) {
            if caches.budget == 0 {
                break;
            }
            let Some(page_obj) = objects.get(&page_id) else {
                continue;
            };
            let scope = resolve_page_resources(page_id, &objects, &mut caches);
            let content_ids = collect_page_content_ids(&page_obj.dict, &objects);
            if content_ids.is_empty() {
                continue;
            }

            let mut page_content = Vec::new();
            for cid in content_ids {
                if caches.budget == 0 {
                    break;
                }
                let Some(cobj) = objects.get(&cid) else {
                    continue;
                };
                let Some(ref raw_stream) = cobj.stream else {
                    continue;
                };
                let limit = caches.budget.min(MAX_DECOMPRESSED_BYTES);
                if limit == 0 {
                    break;
                }
                let Ok(decoded) = decode_stream(&cobj.dict, raw_stream, limit, Some(&objects))
                else {
                    continue;
                };
                caches.budget = caches.budget.saturating_sub(decoded.len());
                if !page_content.is_empty() {
                    page_content.push(b'\n');
                }
                page_content.extend_from_slice(&decoded);
            }

            if !stream_might_draw_text(&page_content) {
                continue;
            }

            let mut state = ContentExecState::new();
            let mut visited_xobjs = BTreeSet::new();
            extract_text_from_stream(
                &page_content,
                &scope,
                &objects,
                &mut caches,
                &mut state,
                &mut lines,
                &mut visited_xobjs,
                0,
            );
            state.flush_line(&mut lines);
        }
    } else {
        // Fallback for malformed PDFs that lack `/Type /Page` dictionaries altogether.
        let global_scope = build_global_fallback_scope(&objects, &mut caches);
        for obj in objects.values() {
            if caches.budget == 0 {
                break;
            }
            if is_non_content_stream_dict(&obj.dict) {
                continue;
            }
            let Some(ref raw_stream) = obj.stream else {
                continue;
            };
            let limit = caches.budget.min(MAX_DECOMPRESSED_BYTES);
            let Ok(content) = decode_stream(&obj.dict, raw_stream, limit, Some(&objects)) else {
                continue;
            };
            caches.budget = caches.budget.saturating_sub(content.len());
            if !stream_might_draw_text(&content) {
                continue;
            }
            let mut state = ContentExecState::new();
            let mut visited_xobjs = BTreeSet::new();
            extract_text_from_stream(
                &content,
                &global_scope,
                &objects,
                &mut caches,
                &mut state,
                &mut lines,
                &mut visited_xobjs,
                0,
            );
            state.flush_line(&mut lines);
        }
    }

    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn stream_might_draw_text(content: &[u8]) -> bool {
    if contains_bytes(content, b"Do") {
        return true;
    }
    contains_bytes(content, b"BT")
        && (contains_bytes(content, b"Tj")
            || contains_bytes(content, b"TJ")
            || contains_bytes(content, b"'")
            || contains_bytes(content, b"\""))
}

fn is_non_content_stream_dict(dict: &[u8]) -> bool {
    has_pdf_key(dict, b"/EmbeddedFile")
        || is_objstm_dict(dict)
        || has_pdf_key(dict, b"/XRef")
        || has_pdf_key(dict, b"/Image")
        || has_pdf_key(dict, b"/CMapName")
}

struct ExtractionCaches {
    budget: usize,
    cmaps: BTreeMap<u32, Option<ToUnicodeCMap>>,
    fonts: BTreeMap<u32, FontDecoder>,
}

#[derive(Debug, Clone, Default)]
struct ResourceScope {
    fonts: HashMap<Vec<u8>, FontDecoder>,
    xobjects: HashMap<Vec<u8>, u32>,
}

impl ResourceScope {
    fn merged_over(&self, parent: &ResourceScope) -> ResourceScope {
        let mut out = parent.clone();
        for (k, v) in &self.fonts {
            out.fonts.insert(k.clone(), v.clone());
        }
        for (k, v) in &self.xobjects {
            out.xobjects.insert(k.clone(), *v);
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SimpleEncoding {
    WinAnsi,
    MacRoman,
    PdfDoc,
    Standard,
}

impl SimpleEncoding {
    fn decode_byte(self, b: u8) -> Option<char> {
        match self {
            Self::WinAnsi => decode_winansi_byte(b),
            Self::MacRoman => decode_macroman_byte(b),
            Self::PdfDoc => decode_pdfdoc_byte(b),
            Self::Standard => decode_standard_byte(b),
        }
    }
}

#[derive(Debug, Clone)]
struct SimpleFontEncoding {
    base: SimpleEncoding,
    differences: HashMap<u8, char>,
}

impl SimpleFontEncoding {
    fn new(base: SimpleEncoding) -> Self {
        Self {
            base,
            differences: HashMap::new(),
        }
    }

    fn decode_byte(&self, b: u8) -> Option<char> {
        if let Some(&ch) = self.differences.get(&b) {
            return if ch == '\0' { None } else { Some(ch) };
        }
        self.base.decode_byte(b)
    }

    fn decode(&self, raw: &[u8]) -> String {
        if raw.len() >= 4 && raw[0] == 0xFE && raw[1] == 0xFF && raw.len().is_multiple_of(2) {
            return decode_utf16be_raw(&raw[2..]);
        }
        let mut out = String::with_capacity(raw.len());
        for &b in raw {
            if let Some(ch) = self.decode_byte(b) {
                out.push(ch);
            }
        }
        out
    }
}

#[derive(Debug, Clone)]
enum FontDecoder {
    ToUnicode {
        cmap: ToUnicodeCMap,
        default_code_len: u8,
        simple_fallback: Option<SimpleFontEncoding>,
    },
    /// Composite Type0 / Identity-H / Identity-V font without a usable `/ToUnicode` CMap.
    /// Emits nothing rather than corrupting text with raw glyph IDs.
    UnmappedComposite,
    /// Predefined `-UTF16-H` / `-UTF16-V` Type0 encoding without `/ToUnicode`.
    Utf16Be,
    /// Standard 1-byte simple font (Type1 / TrueType / Type3) without `/ToUnicode`.
    Simple(SimpleFontEncoding),
}

impl FontDecoder {
    fn decode(&self, raw: &[u8]) -> String {
        match self {
            Self::ToUnicode {
                cmap,
                default_code_len,
                simple_fallback,
            } => {
                if let Some(sf) = simple_fallback {
                    cmap.decode_with_fallback(raw, *default_code_len, |b| sf.decode_byte(b))
                } else {
                    cmap.decode(raw, *default_code_len)
                }
            }
            Self::UnmappedComposite => String::new(),
            Self::Utf16Be => decode_utf16be_raw(raw),
            Self::Simple(sf) => sf.decode(raw),
        }
    }
}

fn decode_utf16be_raw(bytes: &[u8]) -> String {
    let units = bytes
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]));
    let mut out = String::with_capacity(bytes.len() / 2);
    for ch in char::decode_utf16(units).flatten() {
        if ch != '\0' {
            out.push(ch);
        }
    }
    out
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
        let obj_offset = pos + full_match.start();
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
        // Scan for `stream` only up to `endobj` to stay O(N) across PDFs with many non-stream objects.
        let stream_rel = endobj_rel.and_then(|e_rel| find_stream_keyword(&rest[..e_rel]));

        match (stream_rel, endobj_rel) {
            (Some((s_kw_start, s_data_start)), Some(e_rel)) if s_kw_start < e_rel => {
                let dict = rest[..s_kw_start].to_vec();
                let direct_len = parse_direct_int(&dict, b"/Length");
                let stream_bytes = if let Some(len) = direct_len {
                    let data_end = s_data_start.saturating_add(len).min(rest.len());
                    let candidate = &rest[s_data_start..data_end];
                    let after = &rest[data_end..rest.len().min(data_end + 32)];
                    if trim_pdf_ws_start(after).starts_with(b"endstream") {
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
                        file_offset: obj_offset,
                    },
                );
            }
            (_, Some(e_rel)) => {
                let dict = rest[..e_rel].to_vec();
                objects.insert(
                    obj_id,
                    PdfObject {
                        dict,
                        stream: None,
                        file_offset: obj_offset,
                    },
                );
                pos = body_start + e_rel + 6;
            }
            _ => {
                break;
            }
        }
    }

    objects
}

/// Unpack PDF 1.5+ compressed object streams (`/Type /ObjStm`) into `objects`.
/// Returns any fallback `/Filespec` slices recovered from malformed `/ObjStm` lacking `/N`.
fn unpack_objstms(
    objects: &mut BTreeMap<u32, PdfObject>,
    budget: &mut usize,
    propagate_too_large: bool,
) -> Result<Vec<Vec<u8>>, ValidationError> {
    let mut objstm_meta: Vec<(usize, u32, Vec<u8>, Vec<u8>)> = Vec::new();
    for (&obj_id, obj) in objects.iter() {
        if is_objstm_dict(&obj.dict) {
            if let Some(ref raw_stream) = obj.stream {
                objstm_meta.push((obj.file_offset, obj_id, obj.dict.clone(), raw_stream.clone()));
            }
        }
    }
    objstm_meta.sort_by_key(|(offset, id, _, _)| (*offset, *id));

    let mut fallback_filespecs = Vec::new();

    for (stm_offset, _stm_id, stm_dict, raw_stream) in objstm_meta {
        let limit = (*budget).min(MAX_DECOMPRESSED_BYTES);
        if limit == 0 {
            break;
        }
        let decoded = match decode_stream(&stm_dict, &raw_stream, limit, Some(objects)) {
            Ok(d) => d,
            Err(e @ ValidationError::PayloadTooLarge { .. }) if propagate_too_large => {
                return Err(e);
            }
            Err(_) => continue,
        };
        *budget = budget.saturating_sub(decoded.len());

        let Some(first) = parse_direct_int(&stm_dict, b"/First") else {
            continue;
        };
        if first >= decoded.len() {
            continue;
        }

        let header = &decoded[..first];
        let declared_n = parse_direct_int(&stm_dict, b"/N")
            .unwrap_or(MAX_OBJSTM_ENTRIES)
            .min(MAX_OBJSTM_ENTRIES);
        let pairs = parse_objstm_header_pairs(header, declared_n);

        if pairs.is_empty() {
            // Fallback for malformed ObjStm missing index table: recover top-level Filespec dicts.
            let body = &decoded[first..];
            if has_pdf_key(body, b"/Filespec") || has_pdf_key(body, b"/EF") {
                for slice in split_top_level_dicts(body) {
                    if has_pdf_key(&slice, b"/Filespec") || has_pdf_key(&slice, b"/EF") {
                        fallback_filespecs.push(slice);
                    }
                }
            }
            continue;
        }

        for k in 0..pairs.len() {
            let (inner_id, rel_start) = pairs[k];
            let Some(start) = first.checked_add(rel_start) else {
                continue;
            };
            let end = if k + 1 < pairs.len() {
                first
                    .checked_add(pairs[k + 1].1)
                    .unwrap_or(decoded.len())
                    .min(decoded.len())
            } else {
                decoded.len()
            };
            if start >= end || end > decoded.len() {
                continue;
            }
            let should_insert = match objects.get(&inner_id) {
                None => true,
                Some(existing) => existing.file_offset < stm_offset,
            };
            if should_insert {
                objects.insert(
                    inner_id,
                    PdfObject {
                        dict: decoded[start..end].to_vec(),
                        stream: None,
                        file_offset: stm_offset,
                    },
                );
            }
        }
    }

    Ok(fallback_filespecs)
}

fn parse_objstm_header_pairs(header: &[u8], max_pairs: usize) -> Vec<(u32, usize)> {
    let mut nums = Vec::new();
    let mut i = 0usize;
    let limit = max_pairs.saturating_mul(2);
    while i < header.len() && nums.len() < limit {
        while i < header.len() && !header[i].is_ascii_digit() {
            i += 1;
        }
        let start = i;
        while i < header.len() && header[i].is_ascii_digit() {
            i += 1;
        }
        if i > start {
            if let Ok(val) = std::str::from_utf8(&header[start..i])
                .unwrap_or("")
                .parse::<usize>()
            {
                nums.push(val);
            }
        }
    }
    let mut pairs = Vec::with_capacity(nums.len() / 2);
    for chunk in nums.chunks_exact(2) {
        if let Ok(obj_id) = u32::try_from(chunk[0]) {
            pairs.push((obj_id, chunk[1]));
        }
    }
    pairs
}

fn find_stream_keyword(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 6 <= buf.len() {
        if &buf[i..i + 6] == b"stream" {
            let prev_ok = i == 0 || matches!(buf[i - 1], b'\n' | b'\r' | b' ' | b'\t' | b'>');
            if prev_ok {
                let mut after = i + 6;
                while after < buf.len() && matches!(buf[after], b' ' | b'\t') {
                    after += 1;
                }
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

fn decode_stream(
    dict: &[u8],
    raw: &[u8],
    max_bytes: usize,
    objects: Option<&BTreeMap<u32, PdfObject>>,
) -> Result<Vec<u8>, ValidationError> {
    let entries = parse_pdf_dict_entries(dict);
    let filters = extract_stream_filters(&entries, objects);

    if filters.is_empty() {
        if raw.len() >= max_bytes {
            return Err(ValidationError::PayloadTooLarge {
                actual_bytes: raw.len(),
                max_bytes: MAX_XML_BYTES,
            });
        }
        return Ok(raw.to_vec());
    }

    let decode_parms = entries
        .get(b"DecodeParms".as_slice())
        .map(|v| resolve_slice_opt(v, objects));

    let mut current = raw.to_vec();
    for (filter_idx, filter) in filters.iter().enumerate() {
        match filter.as_slice() {
            b"FlateDecode" | b"Fl" => {
                let mut decoder = ZlibDecoder::new(current.as_slice());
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
                if let Some(parms_dict) = select_decode_parms(decode_parms, filter_idx, objects) {
                    out = apply_flate_predictor(&out, parms_dict, max_bytes)?;
                }
                current = out;
            }
            b"ASCIIHexDecode" | b"AHx" => {
                let end = current
                    .iter()
                    .position(|&b| b == b'>')
                    .unwrap_or(current.len());
                let decoded = decode_hex_bytes(&current[..end]);
                if decoded.len() >= max_bytes {
                    return Err(ValidationError::PayloadTooLarge {
                        actual_bytes: decoded.len(),
                        max_bytes: MAX_XML_BYTES,
                    });
                }
                current = decoded;
            }
            b"ASCII85Decode" | b"A85" => {
                current = decode_ascii85(&current, max_bytes)?;
            }
            _ => {
                return Err(ValidationError::InvalidPdf(
                    "unsupported PDF stream filter".to_string(),
                ));
            }
        }
    }

    Ok(current)
}

fn extract_stream_filters(
    entries: &BTreeMap<Vec<u8>, &[u8]>,
    objects: Option<&BTreeMap<u32, PdfObject>>,
) -> Vec<Vec<u8>> {
    let Some(&raw_filter) = entries.get(b"Filter".as_slice()) else {
        return Vec::new();
    };
    let resolved = resolve_slice_opt(raw_filter, objects);
    let trimmed = trim_pdf_ws_start(resolved);
    if trimmed.starts_with(b"[") {
        let mut out = Vec::new();
        for item in parse_pdf_array_items(trimmed) {
            let item_res = resolve_slice_opt(item, objects);
            if let Some(name) = parse_pdf_name_value(item_res) {
                out.push(name);
            }
        }
        out
    } else if let Some(name) = parse_pdf_name_value(trimmed) {
        vec![name]
    } else {
        Vec::new()
    }
}

fn select_decode_parms<'a>(
    decode_parms: Option<&'a [u8]>,
    filter_idx: usize,
    objects: Option<&'a BTreeMap<u32, PdfObject>>,
) -> Option<&'a [u8]> {
    let raw = decode_parms?;
    let trimmed = trim_pdf_ws_start(raw);
    if trimmed.starts_with(b"[") {
        let items = parse_pdf_array_items(trimmed);
        let item = items.get(filter_idx)?;
        let res = resolve_slice_opt(item, objects);
        if trim_pdf_ws_start(res).starts_with(b"<<") {
            Some(res)
        } else {
            None
        }
    } else if trimmed.starts_with(b"<<") {
        Some(trimmed)
    } else {
        None
    }
}

fn apply_flate_predictor(
    data: &[u8],
    parms_dict: &[u8],
    max_bytes: usize,
) -> Result<Vec<u8>, ValidationError> {
    let entries = parse_pdf_dict_entries(parms_dict);
    let predictor = entries
        .get(b"Predictor".as_slice())
        .and_then(|v| parse_pdf_int_value(v))
        .unwrap_or(1);
    if !(10..=15).contains(&predictor) {
        return Ok(data.to_vec());
    }
    let columns = entries
        .get(b"Columns".as_slice())
        .and_then(|v| parse_pdf_int_value(v))
        .unwrap_or(1)
        .max(1);
    let colors = entries
        .get(b"Colors".as_slice())
        .and_then(|v| parse_pdf_int_value(v))
        .unwrap_or(1)
        .max(1);
    let bpc = entries
        .get(b"BitsPerComponent".as_slice())
        .and_then(|v| parse_pdf_int_value(v))
        .unwrap_or(8)
        .max(1);

    let Some(bits_per_row) = columns.checked_mul(colors).and_then(|v| v.checked_mul(bpc)) else {
        return Err(ValidationError::InvalidPdf("predictor overflow".to_string()));
    };
    let row_bytes = bits_per_row.div_ceil(8);
    let bpp = (colors.saturating_mul(bpc)).div_ceil(8).max(1);
    let Some(stride) = row_bytes.checked_add(1) else {
        return Err(ValidationError::InvalidPdf("predictor stride overflow".to_string()));
    };
    if stride == 0 || data.is_empty() {
        return Ok(Vec::new());
    }

    let mut out = Vec::with_capacity(data.len().min(max_bytes));
    let mut prev_row = vec![0u8; row_bytes];
    let mut cur_row = vec![0u8; row_bytes];

    for chunk in data.chunks(stride) {
        if chunk.len() < stride {
            break;
        }
        let filter_type = chunk[0];
        let src = &chunk[1..];
        for i in 0..row_bytes {
            let x = src[i];
            let left = if i >= bpp { cur_row[i - bpp] } else { 0 };
            let up = prev_row[i];
            let up_left = if i >= bpp { prev_row[i - bpp] } else { 0 };
            cur_row[i] = match filter_type {
                0 => x,
                1 => x.wrapping_add(left),
                2 => x.wrapping_add(up),
                3 => x.wrapping_add(((u16::from(left) + u16::from(up)) / 2) as u8),
                4 => x.wrapping_add(paeth_predictor(left, up, up_left)),
                _ => x,
            };
        }
        if out.len().saturating_add(row_bytes) >= max_bytes {
            return Err(ValidationError::PayloadTooLarge {
                actual_bytes: out.len().saturating_add(row_bytes),
                max_bytes: MAX_XML_BYTES,
            });
        }
        out.extend_from_slice(&cur_row);
        prev_row.copy_from_slice(&cur_row);
    }

    Ok(out)
}

fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a_i = i32::from(a);
    let b_i = i32::from(b);
    let c_i = i32::from(c);
    let p = a_i + b_i - c_i;
    let pa = (p - a_i).abs();
    let pb = (p - b_i).abs();
    let pc = (p - c_i).abs();
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

fn decode_ascii85(raw: &[u8], max_bytes: usize) -> Result<Vec<u8>, ValidationError> {
    let mut out = Vec::new();
    let mut tuple = [0u32; 5];
    let mut count = 0usize;
    let mut i = 0usize;

    while i < raw.len() {
        let b = raw[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if b == b'~' && i + 1 < raw.len() && raw[i + 1] == b'>' {
            break;
        }
        if b == b'z' && count == 0 {
            if out.len().saturating_add(4) >= max_bytes {
                return Err(ValidationError::PayloadTooLarge {
                    actual_bytes: out.len() + 4,
                    max_bytes: MAX_XML_BYTES,
                });
            }
            out.extend_from_slice(&[0, 0, 0, 0]);
            i += 1;
            continue;
        }
        if !(b'!'..=b'u').contains(&b) {
            return Err(ValidationError::InvalidPdf("invalid ASCII85 byte".to_string()));
        }
        tuple[count] = u32::from(b - b'!');
        count += 1;
        if count == 5 {
            let val = tuple
                .iter()
                .try_fold(0u64, |acc, &d| acc.checked_mul(85)?.checked_add(u64::from(d)))
                .ok_or_else(|| ValidationError::InvalidPdf("ASCII85 overflow".to_string()))?;
            let val32 = u32::try_from(val)
                .map_err(|_| ValidationError::InvalidPdf("ASCII85 value > u32".to_string()))?;
            if out.len().saturating_add(4) >= max_bytes {
                return Err(ValidationError::PayloadTooLarge {
                    actual_bytes: out.len() + 4,
                    max_bytes: MAX_XML_BYTES,
                });
            }
            out.extend_from_slice(&val32.to_be_bytes());
            count = 0;
        }
        i += 1;
    }

    if count >= 2 {
        for slot in &mut tuple[count..5] {
            *slot = 84;
        }
        let val = tuple
            .iter()
            .try_fold(0u64, |acc, &d| acc.checked_mul(85)?.checked_add(u64::from(d)))
            .ok_or_else(|| ValidationError::InvalidPdf("ASCII85 tail overflow".to_string()))?;
        let val32 = u32::try_from(val)
            .map_err(|_| ValidationError::InvalidPdf("ASCII85 tail > u32".to_string()))?;
        let bytes = val32.to_be_bytes();
        let take_n = count - 1;
        if out.len().saturating_add(take_n) >= max_bytes {
            return Err(ValidationError::PayloadTooLarge {
                actual_bytes: out.len() + take_n,
                max_bytes: MAX_XML_BYTES,
            });
        }
        out.extend_from_slice(&bytes[..take_n]);
    }

    Ok(out)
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

fn trim_pdf_ws_start(mut buf: &[u8]) -> &[u8] {
    loop {
        while let Some(&first) = buf.first() {
            if first.is_ascii_whitespace() {
                buf = &buf[1..];
            } else {
                break;
            }
        }
        if buf.first() == Some(&b'%') {
            if let Some(nl) = buf.iter().position(|&b| b == b'\n' || b == b'\r') {
                buf = &buf[nl + 1..];
                continue;
            }
            return &[];
        }
        return buf;
    }
}

fn skip_pdf_ws_and_comments(buf: &[u8], mut i: usize) -> usize {
    while i < buf.len() {
        if buf[i].is_ascii_whitespace() {
            i += 1;
        } else if buf[i] == b'%' {
            while i < buf.len() && buf[i] != b'\n' && buf[i] != b'\r' {
                i += 1;
            }
        } else {
            break;
        }
    }
    i
}

/// Decode PDF `#XX` hex escapes in a PDF name (without leading `/`).
fn decode_pdf_name(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] == b'#' && i + 2 < raw.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(raw[i + 1]), hex_nibble(raw[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(raw[i]);
        i += 1;
    }
    out
}

/// Strip outer `<< ... >>` of the first top-level PDF dictionary in `buf`.
fn strip_outer_dict(buf: &[u8]) -> Option<&[u8]> {
    let trimmed = trim_pdf_ws_start(buf);
    if !trimmed.starts_with(b"<<") {
        return None;
    }
    let mut i = 2usize;
    let mut depth = 1usize;
    while i < trimmed.len() {
        let b = trimmed[i];
        if b == b'%' {
            while i < trimmed.len() && trimmed[i] != b'\n' && trimmed[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        if b == b'(' {
            if let Some((_, consumed)) = parse_pdf_literal_string(&trimmed[i..]) {
                i += consumed;
                continue;
            }
            i += 1;
            continue;
        }
        if b == b'<' && i + 1 < trimmed.len() && trimmed[i + 1] == b'<' {
            depth += 1;
            i += 2;
            continue;
        }
        if b == b'>' && i + 1 < trimmed.len() && trimmed[i + 1] == b'>' {
            depth -= 1;
            if depth == 0 {
                return Some(&trimmed[2..i]);
            }
            i += 2;
            continue;
        }
        if b == b'<' {
            if let Some(end) = trimmed[i + 1..].iter().position(|&c| c == b'>') {
                i += end + 2;
                continue;
            }
            return None;
        }
        i += 1;
    }
    // Truncated dictionary without closing `>>` — return remaining content defensively.
    Some(&trimmed[2..])
}

/// Parse top-level `/Key Value` pairs from a PDF `<< ... >>` dictionary without being fooled
/// by nested `<< ... >>` sub-dictionaries, arrays, or literal strings.
fn parse_pdf_dict_entries(buf: &[u8]) -> BTreeMap<Vec<u8>, &[u8]> {
    let mut map = BTreeMap::new();
    let Some(inner) = strip_outer_dict(buf) else {
        return map;
    };

    let mut i = 0usize;
    while i < inner.len() {
        i = skip_pdf_ws_and_comments(inner, i);
        if i >= inner.len() {
            break;
        }
        if inner[i] != b'/' {
            // Resync past unexpected token
            if let Some((_, next)) = consume_pdf_value(inner, i) {
                i = next.max(i + 1);
            } else {
                i += 1;
            }
            continue;
        }
        let key_start = i + 1;
        i = key_start;
        while i < inner.len() && !is_pdf_delimiter_or_ws(inner[i]) {
            i += 1;
        }
        let key = decode_pdf_name(&inner[key_start..i]);
        i = skip_pdf_ws_and_comments(inner, i);
        if i >= inner.len() {
            break;
        }
        if let Some((val, next)) = consume_pdf_value(inner, i) {
            map.insert(key, val);
            i = next.max(i + 1);
        } else {
            break;
        }
    }
    map
}

fn consume_pdf_value(buf: &[u8], start: usize) -> Option<(&[u8], usize)> {
    let i = skip_pdf_ws_and_comments(buf, start);
    if i >= buf.len() {
        return None;
    }
    let b = buf[i];

    // Nested dictionary << ... >>
    if b == b'<' && i + 1 < buf.len() && buf[i + 1] == b'<' {
        let mut p = i + 2;
        let mut depth = 1usize;
        while p < buf.len() && depth > 0 {
            if buf[p] == b'%' {
                while p < buf.len() && buf[p] != b'\n' && buf[p] != b'\r' {
                    p += 1;
                }
                continue;
            }
            if buf[p] == b'(' {
                if let Some((_, consumed)) = parse_pdf_literal_string(&buf[p..]) {
                    p += consumed;
                    continue;
                }
                p += 1;
                continue;
            }
            if buf[p] == b'<' && p + 1 < buf.len() && buf[p + 1] == b'<' {
                depth += 1;
                p += 2;
                continue;
            }
            if buf[p] == b'>' && p + 1 < buf.len() && buf[p + 1] == b'>' {
                depth -= 1;
                p += 2;
                continue;
            }
            if buf[p] == b'<' {
                if let Some(end) = buf[p + 1..].iter().position(|&c| c == b'>') {
                    p += end + 2;
                    continue;
                }
                p = buf.len();
                break;
            }
            p += 1;
        }
        return Some((&buf[i..p], p));
    }

    // Hex string <...>
    if b == b'<' {
        if let Some(end) = buf[i + 1..].iter().position(|&c| c == b'>') {
            let p = i + end + 2;
            return Some((&buf[i..p], p));
        }
        return Some((&buf[i..], buf.len()));
    }

    // Array [ ... ]
    if b == b'[' {
        let mut p = i + 1;
        let mut depth = 1usize;
        while p < buf.len() && depth > 0 {
            if buf[p] == b'%' {
                while p < buf.len() && buf[p] != b'\n' && buf[p] != b'\r' {
                    p += 1;
                }
                continue;
            }
            if buf[p] == b'(' {
                if let Some((_, consumed)) = parse_pdf_literal_string(&buf[p..]) {
                    p += consumed;
                    continue;
                }
                p += 1;
                continue;
            }
            if buf[p] == b'<' && (p + 1 >= buf.len() || buf[p + 1] != b'<') {
                if let Some(end) = buf[p + 1..].iter().position(|&c| c == b'>') {
                    p += end + 2;
                    continue;
                }
                p = buf.len();
                break;
            }
            if buf[p] == b'[' {
                depth += 1;
            } else if buf[p] == b']' {
                depth -= 1;
            }
            p += 1;
        }
        return Some((&buf[i..p], p));
    }

    // Literal string (...)
    if b == b'(' {
        if let Some((_, consumed)) = parse_pdf_literal_string(&buf[i..]) {
            return Some((&buf[i..i + consumed], i + consumed));
        }
        return Some((&buf[i..], buf.len()));
    }

    // Name /Foo
    if b == b'/' {
        let mut p = i + 1;
        while p < buf.len() && !is_pdf_delimiter_or_ws(buf[p]) {
            p += 1;
        }
        return Some((&buf[i..p], p));
    }

    // Indirect ref `N G R`
    if b.is_ascii_digit() {
        if let Some((_, consumed)) = parse_indirect_ref(&buf[i..]) {
            let after = i + consumed;
            if after >= buf.len() || is_pdf_delimiter_or_ws(buf[after]) {
                return Some((&buf[i..after], after));
            }
        }
    }

    // Scalar token (number, bool, null)
    let mut p = i;
    while p < buf.len() && !is_pdf_delimiter_or_ws(buf[p]) {
        p += 1;
    }
    if p == i {
        return None;
    }
    Some((&buf[i..p], p))
}

fn parse_pdf_array_items(val: &[u8]) -> Vec<&[u8]> {
    let trimmed = trim_pdf_ws_start(val);
    if !trimmed.starts_with(b"[") {
        return Vec::new();
    }
    let mut items = Vec::new();
    let mut i = 1usize;
    while i < trimmed.len() {
        i = skip_pdf_ws_and_comments(trimmed, i);
        if i >= trimmed.len() || trimmed[i] == b']' {
            break;
        }
        if let Some((item, next)) = consume_pdf_value(trimmed, i) {
            items.push(item);
            i = next.max(i + 1);
        } else {
            break;
        }
    }
    items
}

fn parse_pdf_name_value(val: &[u8]) -> Option<Vec<u8>> {
    let trimmed = trim_pdf_ws_start(val);
    if !trimmed.starts_with(b"/") {
        return None;
    }
    let mut p = 1usize;
    while p < trimmed.len() && !is_pdf_delimiter_or_ws(trimmed[p]) {
        p += 1;
    }
    Some(decode_pdf_name(&trimmed[1..p]))
}

fn parse_pdf_int_value(val: &[u8]) -> Option<usize> {
    let trimmed = trim_pdf_ws_start(val);
    if parse_indirect_ref(trimmed).is_some() {
        return None;
    }
    let mut p = 0;
    while p < trimmed.len() && trimmed[p].is_ascii_digit() {
        p += 1;
    }
    if p == 0 {
        return None;
    }
    std::str::from_utf8(&trimmed[..p]).ok()?.parse().ok()
}

fn parse_indirect_ref_exact(val: &[u8]) -> Option<u32> {
    let trimmed = trim_pdf_ws_start(val);
    let (id, consumed) = parse_indirect_ref(trimmed)?;
    let rest = trim_pdf_ws_start(&trimmed[consumed..]);
    if rest.is_empty() {
        Some(id)
    } else {
        None
    }
}

fn resolve_slice<'a>(val: &'a [u8], objects: &'a BTreeMap<u32, PdfObject>) -> &'a [u8] {
    let mut cur = val;
    for _ in 0..4 {
        if let Some(id) = parse_indirect_ref_exact(cur) {
            if let Some(obj) = objects.get(&id) {
                cur = &obj.dict;
                continue;
            }
        }
        break;
    }
    cur
}

fn resolve_slice_opt<'a>(val: &'a [u8], objects: Option<&'a BTreeMap<u32, PdfObject>>) -> &'a [u8] {
    match objects {
        Some(objs) => resolve_slice(val, objs),
        None => val,
    }
}

/// Collect `/Type /Page` object IDs in document order via `/Catalog -> /Pages -> /Kids`,
/// followed by any unlinked `/Type /Page` objects in deterministic ID order.
fn collect_page_ids(objects: &BTreeMap<u32, PdfObject>) -> Vec<u32> {
    let mut pages = Vec::new();
    let mut visited = BTreeSet::new();

    // Find `/Type /Catalog` -> `/Pages`
    for obj in objects.values() {
        let entries = parse_pdf_dict_entries(&obj.dict);
        if entries
            .get(b"Type".as_slice())
            .and_then(|v| parse_pdf_name_value(v))
            .as_deref()
            == Some(b"Catalog")
        {
            if let Some(pages_root) = entries
                .get(b"Pages".as_slice())
                .and_then(|v| parse_indirect_ref_exact(v))
            {
                walk_page_tree(pages_root, objects, &mut visited, &mut pages, 0);
            }
        }
    }

    // Append any `/Type /Page` not reached via Catalog/Pages (defensive for broken PDFs)
    for (&obj_id, obj) in objects {
        if pages.len() >= MAX_PAGES {
            break;
        }
        if visited.contains(&obj_id) {
            continue;
        }
        let entries = parse_pdf_dict_entries(&obj.dict);
        if entries
            .get(b"Type".as_slice())
            .and_then(|v| parse_pdf_name_value(v))
            .as_deref()
            == Some(b"Page")
        {
            visited.insert(obj_id);
            pages.push(obj_id);
        }
    }

    pages
}

fn walk_page_tree(
    node_id: u32,
    objects: &BTreeMap<u32, PdfObject>,
    visited: &mut BTreeSet<u32>,
    pages: &mut Vec<u32>,
    depth: usize,
) {
    if depth >= MAX_PAGE_TREE_DEPTH || pages.len() >= MAX_PAGES || !visited.insert(node_id) {
        return;
    }
    let Some(obj) = objects.get(&node_id) else {
        return;
    };
    let entries = parse_pdf_dict_entries(&obj.dict);
    let node_type = entries
        .get(b"Type".as_slice())
        .and_then(|v| parse_pdf_name_value(v));
    match node_type.as_deref() {
        Some(b"Page") => {
            pages.push(node_id);
        }
        Some(b"Pages") | None => {
            if let Some(&kids_val) = entries.get(b"Kids".as_slice()) {
                let kids_resolved = resolve_slice(kids_val, objects);
                for item in parse_pdf_array_items(kids_resolved) {
                    if let Some(kid_id) = parse_indirect_ref_exact(item) {
                        walk_page_tree(kid_id, objects, visited, pages, depth + 1);
                    }
                }
            }
        }
        _ => {}
    }
}

fn collect_page_content_ids(page_dict: &[u8], objects: &BTreeMap<u32, PdfObject>) -> Vec<u32> {
    let entries = parse_pdf_dict_entries(page_dict);
    let Some(&contents_val) = entries.get(b"Contents".as_slice()) else {
        return Vec::new();
    };
    let trimmed = trim_pdf_ws_start(contents_val);
    if let Some(obj_id) = parse_indirect_ref_exact(trimmed) {
        if let Some(obj) = objects.get(&obj_id) {
            if obj.stream.is_some() {
                return vec![obj_id];
            }
            // Indirect array object `[5 0 R 6 0 R]`
            let inner = trim_pdf_ws_start(&obj.dict);
            if inner.starts_with(b"[") {
                return parse_pdf_array_items(inner)
                    .into_iter()
                    .filter_map(parse_indirect_ref_exact)
                    .collect();
            }
        }
        return Vec::new();
    }
    if trimmed.starts_with(b"[") {
        return parse_pdf_array_items(trimmed)
            .into_iter()
            .filter_map(parse_indirect_ref_exact)
            .collect();
    }
    Vec::new()
}

/// Resolve `/Resources` for a page, walking up `/Parent` inheritance chain per ISO 32000-1 §7.7.3.4.
fn resolve_page_resources(
    page_id: u32,
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
) -> ResourceScope {
    let mut chain = Vec::new();
    let mut cur_id = Some(page_id);
    let mut seen = BTreeSet::new();

    for _ in 0..MAX_PAGE_TREE_DEPTH {
        let Some(id) = cur_id else {
            break;
        };
        if !seen.insert(id) {
            break;
        }
        let Some(obj) = objects.get(&id) else {
            break;
        };
        let entries = parse_pdf_dict_entries(&obj.dict);
        if let Some(&res_val) = entries.get(b"Resources".as_slice()) {
            chain.push(resolve_slice(res_val, objects));
        }
        cur_id = entries
            .get(b"Parent".as_slice())
            .and_then(|v| parse_indirect_ref_exact(v));
    }

    // Apply from root ancestor down to page so child definitions override inherited ones.
    let mut scope = ResourceScope::default();
    for res_dict in chain.into_iter().rev() {
        let parsed = parse_resources_dict(res_dict, objects, caches);
        scope = parsed.merged_over(&scope);
    }
    scope
}

fn parse_resources_dict(
    res_dict: &[u8],
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
) -> ResourceScope {
    let mut scope = ResourceScope::default();
    let entries = parse_pdf_dict_entries(res_dict);

    if let Some(&font_val) = entries.get(b"Font".as_slice()) {
        let font_dict = resolve_slice(font_val, objects);
        for (font_name, fref) in parse_pdf_dict_entries(font_dict) {
            let decoder = resolve_font_decoder(fref, objects, caches);
            scope.fonts.insert(font_name, decoder);
        }
    }

    if let Some(&xobj_val) = entries.get(b"XObject".as_slice()) {
        let xobj_dict = resolve_slice(xobj_val, objects);
        for (xname, xref) in parse_pdf_dict_entries(xobj_dict) {
            if let Some(xid) = parse_indirect_ref_exact(xref) {
                scope.xobjects.insert(xname, xid);
            }
        }
    }

    scope
}

fn build_global_fallback_scope(
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
) -> ResourceScope {
    let mut scope = ResourceScope::default();
    for obj in objects.values() {
        let entries = parse_pdf_dict_entries(&obj.dict);
        if let Some(&res_val) = entries.get(b"Resources".as_slice()) {
            let res_dict = resolve_slice(res_val, objects);
            let parsed = parse_resources_dict(res_dict, objects, caches);
            scope = parsed.merged_over(&scope);
        }
    }
    scope
}

fn resolve_font_decoder(
    font_val: &[u8],
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
) -> FontDecoder {
    if let Some(font_id) = parse_indirect_ref_exact(font_val) {
        if let Some(cached) = caches.fonts.get(&font_id) {
            return cached.clone();
        }
        let Some(font_obj) = objects.get(&font_id) else {
            return FontDecoder::Simple(SimpleFontEncoding::new(SimpleEncoding::WinAnsi));
        };
        let decoder = build_font_decoder_from_dict(&font_obj.dict, objects, caches);
        caches.fonts.insert(font_id, decoder.clone());
        return decoder;
    }

    build_font_decoder_from_dict(font_val, objects, caches)
}

fn build_font_decoder_from_dict(
    font_dict: &[u8],
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
) -> FontDecoder {
    let entries = parse_pdf_dict_entries(font_dict);
    let subtype = entries
        .get(b"Subtype".as_slice())
        .and_then(|v| parse_pdf_name_value(v));
    let is_type0 = subtype.as_deref() == Some(b"Type0");

    let mut is_identity_encoding = false;
    let mut is_utf16_encoding = false;
    let mut simple_enc = SimpleFontEncoding::new(SimpleEncoding::WinAnsi);

    if let Some(&enc_val) = entries.get(b"Encoding".as_slice()) {
        let enc_resolved = resolve_slice(enc_val, objects);
        if let Some(enc_name) = parse_pdf_name_value(enc_resolved) {
            match enc_name.as_slice() {
                b"Identity-H" | b"Identity-V" => {
                    is_identity_encoding = true;
                }
                b"MacRomanEncoding" => {
                    simple_enc.base = SimpleEncoding::MacRoman;
                }
                b"PDFDocEncoding" => {
                    simple_enc.base = SimpleEncoding::PdfDoc;
                }
                b"StandardEncoding" => {
                    simple_enc.base = SimpleEncoding::Standard;
                }
                b"WinAnsiEncoding" => {
                    simple_enc.base = SimpleEncoding::WinAnsi;
                }
                other if other.ends_with(b"-UTF16-H") || other.ends_with(b"-UTF16-V") => {
                    is_utf16_encoding = true;
                }
                _ => {}
            }
        } else if trim_pdf_ws_start(enc_resolved).starts_with(b"<<") {
            simple_enc = parse_encoding_dict(enc_resolved, objects);
        }
    }

    let is_composite = is_type0 || is_identity_encoding;

    // Look up `/ToUnicode` directly on the font dict (or defensively on first `/DescendantFonts`).
    let tounicode_id = entries
        .get(b"ToUnicode".as_slice())
        .and_then(|v| parse_indirect_ref_exact(v))
        .or_else(|| {
            if !is_type0 {
                return None;
            }
            let desc_val = entries.get(b"DescendantFonts".as_slice())?;
            let desc_arr = resolve_slice(desc_val, objects);
            let first_desc = parse_pdf_array_items(desc_arr).into_iter().next()?;
            let desc_dict = resolve_slice(first_desc, objects);
            let desc_entries = parse_pdf_dict_entries(desc_dict);
            desc_entries
                .get(b"ToUnicode".as_slice())
                .and_then(|v| parse_indirect_ref_exact(v))
        });

    if let Some(tu_id) = tounicode_id {
        if let Some(cmap) = load_tounicode_cmap(tu_id, objects, caches) {
            return FontDecoder::ToUnicode {
                cmap,
                default_code_len: if is_composite { 2 } else { 1 },
                simple_fallback: if is_composite { None } else { Some(simple_enc) },
            };
        }
    }

    if is_utf16_encoding {
        FontDecoder::Utf16Be
    } else if is_composite {
        FontDecoder::UnmappedComposite
    } else {
        FontDecoder::Simple(simple_enc)
    }
}

fn load_tounicode_cmap(
    obj_id: u32,
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
) -> Option<ToUnicodeCMap> {
    if let Some(cached) = caches.cmaps.get(&obj_id) {
        return cached.clone();
    }
    let parsed = (|| {
        let obj = objects.get(&obj_id)?;
        let raw_stream = obj.stream.as_ref()?;
        let limit = caches.budget.min(MAX_CMAP_STREAM_BYTES);
        if limit == 0 {
            return None;
        }
        let decoded = decode_stream(&obj.dict, raw_stream, limit, Some(objects)).ok()?;
        caches.budget = caches.budget.saturating_sub(decoded.len());
        let cmap = ToUnicodeCMap::parse(&decoded);
        if cmap.is_empty() {
            None
        } else {
            Some(cmap)
        }
    })();
    caches.cmaps.insert(obj_id, parsed.clone());
    parsed
}

fn parse_encoding_dict(
    enc_dict: &[u8],
    objects: &BTreeMap<u32, PdfObject>,
) -> SimpleFontEncoding {
    let entries = parse_pdf_dict_entries(enc_dict);
    let base = match entries
        .get(b"BaseEncoding".as_slice())
        .and_then(|v| parse_pdf_name_value(v))
        .as_deref()
    {
        Some(b"MacRomanEncoding") => SimpleEncoding::MacRoman,
        Some(b"PDFDocEncoding") => SimpleEncoding::PdfDoc,
        Some(b"StandardEncoding") => SimpleEncoding::Standard,
        _ => SimpleEncoding::WinAnsi,
    };

    let mut enc = SimpleFontEncoding::new(base);
    if let Some(&diff_val) = entries.get(b"Differences".as_slice()) {
        let diff_arr = resolve_slice(diff_val, objects);
        let mut code: Option<u16> = None;
        for item in parse_pdf_array_items(diff_arr) {
            if let Some(n) = parse_pdf_int_value(item) {
                code = u16::try_from(n).ok().filter(|&v| v <= 255);
            } else if let Some(name) = parse_pdf_name_value(item) {
                if let Some(cur) = code {
                    if cur <= 255 {
                        if let Some(ch) = adobe_glyph_name_to_char(&name) {
                            enc.differences.insert(cur as u8, ch);
                        }
                        code = Some(cur + 1);
                    }
                }
            }
        }
    }
    enc
}

fn adobe_glyph_name_to_char(name: &[u8]) -> Option<char> {
    if name.len() == 1 && name[0].is_ascii_alphabetic() {
        return Some(char::from(name[0]));
    }
    match name {
        b"space" | b"nbspace" => Some(' '),
        b"Euro" => Some('€'),
        b"dollar" => Some('$'),
        b"sterling" => Some('£'),
        b"yen" => Some('¥'),
        b"cent" => Some('¢'),
        b"adieresis" => Some('ä'),
        b"odieresis" => Some('ö'),
        b"udieresis" => Some('ü'),
        b"Adieresis" => Some('Ä'),
        b"Odieresis" => Some('Ö'),
        b"Udieresis" => Some('Ü'),
        b"germandbls" => Some('ß'),
        b"zero" => Some('0'),
        b"one" => Some('1'),
        b"two" => Some('2'),
        b"three" => Some('3'),
        b"four" => Some('4'),
        b"five" => Some('5'),
        b"six" => Some('6'),
        b"seven" => Some('7'),
        b"eight" => Some('8'),
        b"nine" => Some('9'),
        b"period" => Some('.'),
        b"comma" => Some(','),
        b"hyphen" | b"minus" => Some('-'),
        b"endash" => Some('–'),
        b"emdash" => Some('—'),
        b"colon" => Some(':'),
        b"semicolon" => Some(';'),
        b"slash" => Some('/'),
        b"percent" => Some('%'),
        b"plus" => Some('+'),
        b"asterisk" => Some('*'),
        b"parenleft" => Some('('),
        b"parenright" => Some(')'),
        b"numbersign" => Some('#'),
        b"section" => Some('§'),
        b"ampersand" => Some('&'),
        b"at" => Some('@'),
        b"underscore" => Some('_'),
        b"quotedblbase" => Some('„'),
        b"quotedblleft" => Some('“'),
        b"quotedblright" => Some('”'),
        _ => {
            // `uniXXXX` or `uXXXX` Adobe Glyph List convention
            let hex = name
                .strip_prefix(b"uni")
                .filter(|h| h.len() == 4)
                .or_else(|| name.strip_prefix(b"u").filter(|h| (4..=6).contains(&h.len())))?;
            let s = std::str::from_utf8(hex).ok()?;
            let cp = u32::from_str_radix(s, 16).ok()?;
            char::from_u32(cp)
        }
    }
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

    let (ef_inner, after_ef_slice): (&[u8], &[u8]) = if p + 1 < dict.len()
        && dict[p] == b'<'
        && dict[p + 1] == b'<'
    {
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
        return decode_utf16be_raw(&raw[2..]);
    }
    // UTF-8 if valid and contains no NUL bytes
    if !raw.contains(&0) {
        if let Ok(s) = std::str::from_utf8(raw) {
            return s.to_string();
        }
    }
    // WinAnsi / Windows-1252 fallback (0x80 -> Euro sign €)
    raw.iter().filter_map(|&b| decode_winansi_byte(b)).collect()
}

fn decode_winansi_byte(b: u8) -> Option<char> {
    match b {
        0x09 => Some(' '),
        0x00..=0x1F | 0x7F => None,
        0x20..=0x7E | 0xA0..=0xFF => Some(char::from(b)),
        0x80 => Some('€'),
        0x82 => Some('‚'),
        0x83 => Some('ƒ'),
        0x84 => Some('„'),
        0x85 => Some('…'),
        0x86 => Some('†'),
        0x87 => Some('‡'),
        0x88 => Some('ˆ'),
        0x89 => Some('‰'),
        0x8A => Some('Š'),
        0x8B => Some('‹'),
        0x8C => Some('Œ'),
        0x8E => Some('Ž'),
        0x91 => Some('‘'),
        0x92 => Some('’'),
        0x93 => Some('“'),
        0x94 => Some('”'),
        0x95 => Some('•'),
        0x96 => Some('–'),
        0x97 => Some('—'),
        0x98 => Some('˜'),
        0x99 => Some('™'),
        0x9A => Some('š'),
        0x9B => Some('›'),
        0x9C => Some('œ'),
        0x9E => Some('ž'),
        0x9F => Some('Ÿ'),
        _ => None,
    }
}

fn decode_macroman_byte(b: u8) -> Option<char> {
    const HIGH: [char; 128] = [
        'Ä', 'Å', 'Ç', 'É', 'Ñ', 'Ö', 'Ü', 'á', 'à', 'â', 'ä', 'ã', 'å', 'ç', 'é', 'è',
        'ê', 'ë', 'í', 'ì', 'î', 'ï', 'ñ', 'ó', 'ò', 'ô', 'ö', 'õ', 'ú', 'ù', 'û', 'ü',
        '†', '°', '¢', '£', '§', '•', '¶', 'ß', '®', '©', '™', '´', '¨', '≠', 'Æ', 'Ø',
        '∞', '±', '≤', '≥', '¥', 'µ', '∂', '∑', '∏', 'π', '∫', 'ª', 'º', 'Ω', 'æ', 'ø',
        '¿', '¡', '¬', '√', 'ƒ', '≈', '∆', '«', '»', '…', '\u{00A0}', 'À', 'Ã', 'Õ', 'Œ', 'œ',
        '–', '—', '“', '”', '‘', '’', '÷', '◊', 'ÿ', 'Ÿ', '⁄', '€', '‹', '›', 'ﬁ', 'ﬂ',
        '‡', '·', '‚', '„', '‰', 'Â', 'Ê', 'Á', 'Ë', 'È', 'Í', 'Î', 'Ï', 'Ì', 'Ó', 'Ô',
        '\u{F8FF}', 'Ò', 'Ú', 'Û', 'Ù', 'ı', 'ˆ', '˜', '¯', '˘', '˙', '˚', '¸', '˝', '˛', 'ˇ',
    ];
    match b {
        0x09 => Some(' '),
        0x00..=0x1F | 0x7F => None,
        0x20..=0x7E => Some(char::from(b)),
        0x80..=0xFF => Some(HIGH[(b - 0x80) as usize]),
    }
}

fn decode_pdfdoc_byte(b: u8) -> Option<char> {
    match b {
        0x09 => Some(' '),
        0x00..=0x1F | 0x7F => None,
        0x20..=0x7E | 0xA1..=0xFF => Some(char::from(b)),
        0x80 => Some('•'),
        0x81 => Some('†'),
        0x82 => Some('‡'),
        0x83 => Some('…'),
        0x84 => Some('—'),
        0x85 => Some('–'),
        0x86 => Some('ƒ'),
        0x87 => Some('⁄'),
        0x88 => Some('‹'),
        0x89 => Some('›'),
        0x8A => Some('−'),
        0x8B => Some('‰'),
        0x8C => Some('„'),
        0x8D => Some('“'),
        0x8E => Some('”'),
        0x8F => Some('‘'),
        0x90 => Some('’'),
        0x91 => Some('‚'),
        0x92 => Some('™'),
        0x93 => Some('ﬁ'),
        0x94 => Some('ﬂ'),
        0x95 => Some('Ł'),
        0x96 => Some('Œ'),
        0x97 => Some('Š'),
        0x98 => Some('Ÿ'),
        0x99 => Some('Ž'),
        0x9A => Some('ı'),
        0x9B => Some('ł'),
        0x9C => Some('œ'),
        0x9D => Some('š'),
        0x9E => Some('ž'),
        0xA0 => Some('€'),
        _ => None,
    }
}

fn decode_standard_byte(b: u8) -> Option<char> {
    match b {
        0x09 => Some(' '),
        0x00..=0x1F | 0x7F => None,
        0x20..=0x7E => Some(char::from(b)),
        0xA1 => Some('¡'),
        0xA2 => Some('¢'),
        0xA3 => Some('£'),
        0xA4 => Some('⁄'),
        0xA5 => Some('¥'),
        0xA6 => Some('ƒ'),
        0xA7 => Some('§'),
        0xA8 => Some('¤'),
        0xA9 => Some('\''),
        0xAA => Some('“'),
        0xAB => Some('«'),
        0xAC => Some('‹'),
        0xAD => Some('›'),
        0xAE => Some('ﬁ'),
        0xAF => Some('ﬂ'),
        0xB1 => Some('–'),
        0xB2 => Some('†'),
        0xB3 => Some('‡'),
        0xB4 => Some('·'),
        0xB6 => Some('¶'),
        0xB7 => Some('•'),
        0xB8 => Some('‚'),
        0xB9 => Some('„'),
        0xBA => Some('”'),
        0xBB => Some('»'),
        0xBC => Some('…'),
        0xBD => Some('‰'),
        0xBF => Some('¿'),
        0xD0 => Some('—'),
        0xE1 => Some('Æ'),
        0xE3 => Some('ª'),
        0xE8 => Some('Ł'),
        0xE9 => Some('Ø'),
        0xEA => Some('Œ'),
        0xEB => Some('º'),
        0xF1 => Some('æ'),
        0xF5 => Some('ı'),
        0xF8 => Some('ł'),
        0xF9 => Some('ø'),
        0xFA => Some('œ'),
        0xFB => Some('ß'),
        _ => None,
    }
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

#[derive(Debug, Clone)]
enum TjElement {
    Bytes(Vec<u8>),
    Kern(f64),
}

#[derive(Debug, Clone)]
struct GraphicsState {
    ctm: [f64; 6],
    font_name: Option<Vec<u8>>,
    font_size: f64,
}

const IDENTITY_MATRIX: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn mat_mul(a: [f64; 6], b: [f64; 6]) -> [f64; 6] {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn estimate_text_width_em(s: &str) -> f64 {
    s.chars()
        .map(|c| match c {
            'i' | 'l' | 'I' | '1' | '.' | ',' | ':' | ';' | '!' | '|' | '\'' | ' ' => 0.28,
            'm' | 'w' | 'M' | 'W' | '%' | '€' => 0.80,
            'A'..='Z' | 'Ä' | 'Ö' | 'Ü' => 0.66,
            _ => 0.52,
        })
        .sum()
}

struct ContentExecState {
    ctm: [f64; 6],
    font_name: Option<Vec<u8>>,
    font_size: f64,
    gstate_stack: Vec<GraphicsState>,
    text_matrix: [f64; 6],
    line_matrix: [f64; 6],
    text_leading: f64,
    in_text: bool,
    positioned_in_bt: bool,
    current_line: String,
    last_page_pos: Option<(f64, f64)>,
    line_origin_x: Option<f64>,
    run_estimated_width_pts: f64,
}

impl ContentExecState {
    fn new() -> Self {
        Self {
            ctm: IDENTITY_MATRIX,
            font_name: None,
            font_size: 10.0,
            gstate_stack: Vec::new(),
            text_matrix: IDENTITY_MATRIX,
            line_matrix: IDENTITY_MATRIX,
            text_leading: 0.0,
            in_text: false,
            positioned_in_bt: false,
            current_line: String::new(),
            last_page_pos: None,
            line_origin_x: None,
            run_estimated_width_pts: 0.0,
        }
    }

    fn flush_line(&mut self, out: &mut Vec<String>) {
        let trimmed = self.current_line.trim();
        if !trimmed.is_empty() {
            out.push(trimmed.to_string());
        }
        self.current_line.clear();
        self.line_origin_x = None;
        self.run_estimated_width_pts = 0.0;
    }

    fn eff_matrix(&self) -> [f64; 6] {
        mat_mul(self.text_matrix, self.ctm)
    }

    fn eff_font_size(&self) -> f64 {
        let eff = self.eff_matrix();
        let scale = eff[0].hypot(eff[1]);
        let sz = (self.font_size * scale).abs();
        if sz.is_finite() && sz > 0.1 {
            sz
        } else {
            10.0
        }
    }

    fn on_text_position_changed(&mut self, out: &mut Vec<String>) {
        let eff = self.eff_matrix();
        let new_px = eff[4];
        let new_py = eff[5];
        if !new_px.is_finite() || !new_py.is_finite() {
            return;
        }
        let eff_size = self.eff_font_size();

        if let Some((prev_px, prev_py)) = self.last_page_pos {
            if (new_py - prev_py).abs() > 0.5 {
                self.flush_line(out);
                self.line_origin_x = Some(new_px);
                self.run_estimated_width_pts = 0.0;
            } else {
                let origin_x = self.line_origin_x.unwrap_or(prev_px);
                let dx = new_px - origin_x;
                let gap = dx - self.run_estimated_width_pts;
                let space_thresh = (eff_size * 0.22).max(1.5);
                if !self.current_line.is_empty()
                    && !self.current_line.ends_with(char::is_whitespace)
                    && (dx < -0.5 || gap >= space_thresh)
                {
                    self.current_line.push(' ');
                }
                self.line_origin_x = Some(new_px);
                self.run_estimated_width_pts = 0.0;
            }
        } else {
            self.line_origin_x = Some(new_px);
            self.run_estimated_width_pts = 0.0;
        }
        self.last_page_pos = Some((new_px, new_py));
    }

    fn decode_bytes(&self, raw: &[u8], scope: &ResourceScope) -> String {
        if let Some(ref fname) = self.font_name {
            if let Some(decoder) = scope.fonts.get(fname) {
                return decoder.decode(raw);
            }
        }
        decode_pdf_text_string(raw)
    }

    fn emit_text_chunk(&mut self, chunk: &str, out: &mut Vec<String>) {
        if chunk.is_empty() {
            return;
        }
        if !self.positioned_in_bt {
            self.on_text_position_changed(out);
            self.positioned_in_bt = true;
        }
        let eff_size = self.eff_font_size();
        self.current_line.push_str(chunk);
        self.run_estimated_width_pts += estimate_text_width_em(chunk) * eff_size;
    }

    fn emit_tj_array(&mut self, elems: &[TjElement], scope: &ResourceScope, out: &mut Vec<String>) {
        if elems.is_empty() {
            return;
        }
        if !self.positioned_in_bt {
            self.on_text_position_changed(out);
            self.positioned_in_bt = true;
        }
        let eff_size = self.eff_font_size();
        let mut combined = String::new();
        let mut extra_kern_pts = 0.0f64;

        for elem in elems {
            match elem {
                TjElement::Bytes(raw) => {
                    let s = self.decode_bytes(raw, scope);
                    combined.push_str(&s);
                }
                TjElement::Kern(kern) => {
                    if *kern <= -180.0 && !combined.is_empty() && !combined.ends_with(' ') {
                        combined.push(' ');
                        if kern.is_finite() {
                            extra_kern_pts += ((-kern / 1000.0) - 0.28).max(0.0) * eff_size;
                        }
                    } else if kern.is_finite() {
                        extra_kern_pts += (-kern / 1000.0) * eff_size;
                    }
                }
            }
        }

        if !combined.is_empty() {
            self.current_line.push_str(&combined);
            self.run_estimated_width_pts +=
                (estimate_text_width_em(&combined) * eff_size + extra_kern_pts).max(0.0);
        }
    }
}

/// Extract text lines from a PDF content stream (and any invoked Form XObjects `/Do`),
/// tracking graphics state (`q`/`Q`, `cm`), current font (`Tf`), text matrix (`Td`/`TD`/`Tm`/`T*`),
/// and decoding `Tj`/`TJ`/`'`/`"` strings via the active font's `/ToUnicode` CMap or encoding.
#[allow(clippy::too_many_arguments)]
fn extract_text_from_stream(
    content: &[u8],
    scope: &ResourceScope,
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
    state: &mut ContentExecState,
    out_lines: &mut Vec<String>,
    visited_xobjs: &mut BTreeSet<u32>,
    depth: usize,
) {
    let mut i = 0usize;
    let mut pending_nums: Vec<f64> = Vec::new();
    let mut last_name: Option<Vec<u8>> = None;
    let mut pending_raw_str: Option<Vec<u8>> = None;
    let mut pending_tj_array: Option<Vec<TjElement>> = None;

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
                if state.in_text {
                    pending_raw_str = Some(raw);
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
            let mut elems = Vec::new();
            while i < content.len() && content[i] != b']' {
                let c = content[i];
                if c.is_ascii_whitespace() {
                    i += 1;
                    continue;
                }
                if c == b'%' {
                    while i < content.len() && content[i] != b'\n' && content[i] != b'\r' {
                        i += 1;
                    }
                    continue;
                }
                if c == b'(' {
                    if let Some((raw, consumed)) = parse_pdf_literal_string(&content[i..]) {
                        elems.push(TjElement::Bytes(raw));
                        i += consumed;
                        continue;
                    }
                } else if c == b'<' && i + 1 < content.len() && content[i + 1] != b'<' {
                    if let Some(end) = content[i + 1..].iter().position(|&ch| ch == b'>') {
                        let raw = decode_hex_bytes(&content[i + 1..i + 1 + end]);
                        elems.push(TjElement::Bytes(raw));
                        i += end + 2;
                        continue;
                    }
                } else if c == b'-' || c == b'+' || c == b'.' || c.is_ascii_digit() {
                    let start = i;
                    i += 1;
                    while i < content.len()
                        && (content[i].is_ascii_digit() || content[i] == b'.')
                    {
                        i += 1;
                    }
                    if let Ok(kern) = std::str::from_utf8(&content[start..i])
                        .unwrap_or("")
                        .parse::<f64>()
                    {
                        elems.push(TjElement::Kern(kern));
                    }
                    continue;
                }
                i += 1;
            }
            if i < content.len() && content[i] == b']' {
                i += 1;
            }
            if state.in_text {
                pending_tj_array = Some(elems);
            }
            continue;
        }

        // Inline dictionary << ... >> (e.g. PDF/A-3 tagged marked-content BDC/DP property dicts)
        // Skip atomically so keys, strings, or numbers inside `<< ... >>` never pollute text state.
        if b == b'<' && i + 1 < content.len() && content[i + 1] == b'<' {
            if let Some((_, next)) = consume_pdf_value(content, i) {
                i = next.max(i + 2);
            } else {
                i += 2;
            }
            continue;
        }

        // Hex string <...>
        if b == b'<' {
            if let Some(end) = content[i + 1..].iter().position(|&c| c == b'>') {
                if state.in_text {
                    let raw = decode_hex_bytes(&content[i + 1..i + 1 + end]);
                    pending_raw_str = Some(raw);
                }
                i += end + 2;
                continue;
            }
            i += 1;
            continue;
        }

        if b == b'>' {
            i += 1;
            continue;
        }

        // Name /Foo
        if b == b'/' {
            let start = i + 1;
            i = start;
            while i < content.len() && !is_pdf_delimiter_or_ws(content[i]) {
                i += 1;
            }
            last_name = Some(decode_pdf_name(&content[start..i]));
            continue;
        }

        // Single-char text show operators: ' (T* then Tj) and " (set spacing, T*, Tj)
        if b == b'\'' || b == b'"' {
            if state.in_text {
                state.flush_line(out_lines);
                state.line_matrix = mat_mul(
                    [1.0, 0.0, 0.0, 1.0, 0.0, -state.text_leading],
                    state.line_matrix,
                );
                state.text_matrix = state.line_matrix;
                state.positioned_in_bt = true;
                let eff = state.eff_matrix();
                if eff[4].is_finite() && eff[5].is_finite() {
                    state.last_page_pos = Some((eff[4], eff[5]));
                    state.line_origin_x = Some(eff[4]);
                }
                if let Some(raw) = pending_raw_str.take() {
                    let s = state.decode_bytes(&raw, scope);
                    state.emit_text_chunk(&s, out_lines);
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
                if pending_nums.len() < 12 {
                    pending_nums.push(num);
                }
                continue;
            }
        }

        match tok {
            b"q" => {
                if state.gstate_stack.len() < MAX_GSTATE_DEPTH {
                    state.gstate_stack.push(GraphicsState {
                        ctm: state.ctm,
                        font_name: state.font_name.clone(),
                        font_size: state.font_size,
                    });
                }
                pending_nums.clear();
            }
            b"Q" => {
                if let Some(saved) = state.gstate_stack.pop() {
                    state.ctm = saved.ctm;
                    state.font_name = saved.font_name;
                    state.font_size = saved.font_size;
                }
                pending_nums.clear();
            }
            b"cm" => {
                if pending_nums.len() >= 6 {
                    let n = pending_nums.len();
                    let m = [
                        pending_nums[n - 6],
                        pending_nums[n - 5],
                        pending_nums[n - 4],
                        pending_nums[n - 3],
                        pending_nums[n - 2],
                        pending_nums[n - 1],
                    ];
                    if m.iter().all(|v| v.is_finite()) {
                        state.ctm = mat_mul(m, state.ctm);
                    }
                }
                pending_nums.clear();
            }
            b"Tf" => {
                if let Some(fname) = last_name.take() {
                    state.font_name = Some(fname);
                }
                if let Some(&sz) = pending_nums.last() {
                    if sz.is_finite() && sz.abs() > 0.01 {
                        state.font_size = sz.abs();
                    }
                }
                pending_nums.clear();
            }
            b"TL" => {
                if let Some(&leading) = pending_nums.last() {
                    if leading.is_finite() {
                        state.text_leading = leading;
                    }
                }
                pending_nums.clear();
            }
            b"BT" => {
                state.in_text = true;
                state.text_matrix = IDENTITY_MATRIX;
                state.line_matrix = IDENTITY_MATRIX;
                state.positioned_in_bt = false;
                pending_nums.clear();
                pending_raw_str = None;
                pending_tj_array = None;
            }
            b"ET" => {
                if !state.positioned_in_bt {
                    state.flush_line(out_lines);
                    state.last_page_pos = None;
                }
                state.in_text = false;
                state.positioned_in_bt = false;
                pending_nums.clear();
                pending_raw_str = None;
                pending_tj_array = None;
            }
            b"Tj" => {
                if state.in_text {
                    if let Some(raw) = pending_raw_str.take() {
                        let s = state.decode_bytes(&raw, scope);
                        state.emit_text_chunk(&s, out_lines);
                    }
                }
                pending_nums.clear();
            }
            b"TJ" => {
                if state.in_text {
                    if let Some(elems) = pending_tj_array.take() {
                        state.emit_tj_array(&elems, scope, out_lines);
                    }
                }
                pending_nums.clear();
            }
            b"T*" => {
                if state.in_text {
                    state.flush_line(out_lines);
                    state.line_matrix = mat_mul(
                        [1.0, 0.0, 0.0, 1.0, 0.0, -state.text_leading],
                        state.line_matrix,
                    );
                    state.text_matrix = state.line_matrix;
                    state.positioned_in_bt = true;
                    let eff = state.eff_matrix();
                    if eff[4].is_finite() && eff[5].is_finite() {
                        state.last_page_pos = Some((eff[4], eff[5]));
                        state.line_origin_x = Some(eff[4]);
                    }
                }
                pending_nums.clear();
            }
            b"Td" | b"TD" => {
                if state.in_text && pending_nums.len() >= 2 {
                    let n = pending_nums.len();
                    let tx = pending_nums[n - 2];
                    let ty = pending_nums[n - 1];
                    if tx.is_finite() && ty.is_finite() {
                        if tok == b"TD" {
                            state.text_leading = -ty;
                        }
                        state.line_matrix =
                            mat_mul([1.0, 0.0, 0.0, 1.0, tx, ty], state.line_matrix);
                        state.text_matrix = state.line_matrix;
                        state.on_text_position_changed(out_lines);
                        state.positioned_in_bt = true;
                    }
                }
                pending_nums.clear();
            }
            b"Tm" => {
                if state.in_text && pending_nums.len() >= 6 {
                    let n = pending_nums.len();
                    let m = [
                        pending_nums[n - 6],
                        pending_nums[n - 5],
                        pending_nums[n - 4],
                        pending_nums[n - 3],
                        pending_nums[n - 2],
                        pending_nums[n - 1],
                    ];
                    if m.iter().all(|v| v.is_finite()) {
                        state.line_matrix = m;
                        state.text_matrix = m;
                        state.on_text_position_changed(out_lines);
                        state.positioned_in_bt = true;
                    }
                }
                pending_nums.clear();
            }
            b"Do" => {
                if depth < MAX_FORM_DEPTH {
                    if let Some(xname) = last_name.take() {
                        if let Some(&xobj_id) = scope.xobjects.get(&xname) {
                            execute_form_xobject(
                                xobj_id,
                                scope,
                                objects,
                                caches,
                                state,
                                out_lines,
                                visited_xobjs,
                                depth,
                            );
                        }
                    }
                }
                pending_nums.clear();
            }
            b"BDC" | b"BMC" | b"DP" | b"MP" | b"EMC" => {
                last_name = None;
                pending_nums.clear();
            }
            _ => {
                pending_nums.clear();
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_form_xobject(
    xobj_id: u32,
    parent_scope: &ResourceScope,
    objects: &BTreeMap<u32, PdfObject>,
    caches: &mut ExtractionCaches,
    state: &mut ContentExecState,
    out_lines: &mut Vec<String>,
    visited_xobjs: &mut BTreeSet<u32>,
    depth: usize,
) {
    if depth >= MAX_FORM_DEPTH || caches.budget == 0 || !visited_xobjs.insert(xobj_id) {
        return;
    }

    let Some(xobj) = objects.get(&xobj_id) else {
        visited_xobjs.remove(&xobj_id);
        return;
    };
    let entries = parse_pdf_dict_entries(&xobj.dict);
    let is_form = entries
        .get(b"Subtype".as_slice())
        .and_then(|v| parse_pdf_name_value(v))
        .as_deref()
        == Some(b"Form");
    if !is_form {
        visited_xobjs.remove(&xobj_id);
        return;
    }

    let Some(ref raw_stream) = xobj.stream else {
        visited_xobjs.remove(&xobj_id);
        return;
    };
    let limit = caches.budget.min(MAX_DECOMPRESSED_BYTES);
    let Ok(decoded) = decode_stream(&xobj.dict, raw_stream, limit, Some(objects)) else {
        visited_xobjs.remove(&xobj_id);
        return;
    };
    caches.budget = caches.budget.saturating_sub(decoded.len());

    if !stream_might_draw_text(&decoded) {
        visited_xobjs.remove(&xobj_id);
        return;
    }

    let child_scope = match entries.get(b"Resources".as_slice()) {
        Some(&res_val) => {
            let res_dict = resolve_slice(res_val, objects);
            parse_resources_dict(res_dict, objects, caches).merged_over(parent_scope)
        }
        None => parent_scope.clone(),
    };

    let saved_ctm = state.ctm;
    let saved_font = state.font_name.clone();
    let saved_size = state.font_size;
    let saved_in_text = state.in_text;
    let saved_positioned = state.positioned_in_bt;

    if let Some(&mat_val) = entries.get(b"Matrix".as_slice()) {
        let mat_arr = resolve_slice(mat_val, objects);
        let nums: Vec<f64> = parse_pdf_array_items(mat_arr)
            .into_iter()
            .filter_map(|item| std::str::from_utf8(item).ok()?.parse::<f64>().ok())
            .collect();
        if nums.len() >= 6 && nums[..6].iter().all(|v| v.is_finite()) {
            let form_m = [nums[0], nums[1], nums[2], nums[3], nums[4], nums[5]];
            state.ctm = mat_mul(form_m, state.ctm);
        }
    }

    state.in_text = false;
    state.positioned_in_bt = false;

    extract_text_from_stream(
        &decoded,
        &child_scope,
        objects,
        caches,
        state,
        out_lines,
        visited_xobjs,
        depth + 1,
    );

    state.ctm = saved_ctm;
    state.font_name = saved_font;
    state.font_size = saved_size;
    state.in_text = saved_in_text;
    state.positioned_in_bt = saved_positioned;

    visited_xobjs.remove(&xobj_id);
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
