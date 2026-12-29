// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

//! Pure-Rust PDF `/ToUnicode` CMap parser and glyph-to-Unicode decoder (ISO 32000-1 §9.10.3).
//!
//! Supports:
//! - `begincodespacerange` / `endcodespacerange` (1- to 4-byte per-byte codespace ranges)
//! - `beginbfchar` / `endbfchar` (single BMP chars, multi-char ligatures, UTF-16BE surrogate pairs)
//! - `beginbfrange` / `endbfrange` (both sequential `<lo> <hi> <dst>` and array `<lo> <hi> [...]` forms)
//! - Compact O(1)-memory sequential ranges (immune to `<00000000> <FFFFFFFF>` DoS bombs)
//! - Graceful degradation on truncated, malformed, or out-of-spec CMap streams (zero panics)

use std::collections::HashMap;

/// Maximum explicit mappings (`bfchar` + array-form `bfrange` elements) stored per CMap.
const MAX_CMAP_EXPLICIT_ENTRIES: usize = 65_536;
/// Maximum sequential `bfrange` records stored per CMap.
const MAX_CMAP_RANGES: usize = 65_536;
/// Maximum `codespacerange` entries stored per CMap.
const MAX_CODESPACE_RANGES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
struct CodeSpaceRange {
    len: u8,
    lo: [u8; 4],
    hi: [u8; 4],
}

impl CodeSpaceRange {
    fn matches(&self, slice: &[u8]) -> bool {
        let len = self.len as usize;
        if slice.len() < len {
            return false;
        }
        (0..len).all(|k| slice[k] >= self.lo[k] && slice[k] <= self.hi[k])
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct BfRange {
    len: u8,
    start: u32,
    end: u32,
    dst_bytes: Vec<u8>,
}

/// Parsed PDF `/ToUnicode` CMap mapping character codes (1–4 bytes) to Unicode strings.
#[derive(Debug, Clone, Default)]
pub(crate) struct ToUnicodeCMap {
    codespaces: Vec<CodeSpaceRange>,
    char_map: HashMap<(u8, u32), String>,
    ranges: Vec<BfRange>,
    inferred_lens: Vec<u8>,
}

impl ToUnicodeCMap {
    /// Parse a decompressed PDF `/ToUnicode` CMap stream. Never panics on malformed input.
    pub(crate) fn parse(data: &[u8]) -> Self {
        let tokens = tokenize_cmap(data);
        let mut cmap = Self::default();
        let mut seen_lens = [false; 5];

        let mut idx = 0usize;
        while idx < tokens.len() {
            match &tokens[idx] {
                CMapToken::Keyword(b"begincodespacerange") => {
                    idx += 1;
                    idx = parse_codespace_section(&tokens, idx, &mut cmap.codespaces);
                }
                CMapToken::Keyword(b"beginbfchar") => {
                    idx += 1;
                    idx = parse_bfchar_section(&tokens, idx, &mut cmap.char_map, &mut seen_lens);
                }
                CMapToken::Keyword(b"beginbfrange") => {
                    idx += 1;
                    idx = parse_bfrange_section(
                        &tokens,
                        idx,
                        &mut cmap.char_map,
                        &mut cmap.ranges,
                        &mut seen_lens,
                    );
                }
                _ => {
                    idx += 1;
                }
            }
        }

        for (len, &seen) in seen_lens.iter().enumerate().skip(1) {
            if seen {
                cmap.inferred_lens.push(len as u8);
            }
        }

        cmap
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.char_map.is_empty() && self.ranges.is_empty()
    }

    /// Decode a raw PDF string byte sequence into Unicode using this CMap.
    /// Unmapped character codes are skipped (never emitted as raw Latin-1/NUL garbage).
    pub(crate) fn decode(&self, raw: &[u8], default_code_len: u8) -> String {
        self.decode_with_fallback(raw, default_code_len, |_| None)
    }

    /// Decode a raw PDF string byte sequence, optionally calling `fallback_byte` for
    /// unmapped 1-byte codes (used only for simple 1-byte fonts with partial `/ToUnicode`).
    pub(crate) fn decode_with_fallback<F>(
        &self,
        raw: &[u8],
        default_code_len: u8,
        mut fallback_byte: F,
    ) -> String
    where
        F: FnMut(u8) -> Option<char>,
    {
        let mut out = String::new();
        let mut pos = 0usize;
        let min_cs_len = self
            .codespaces
            .iter()
            .map(|r| r.len as usize)
            .min()
            .unwrap_or(1);

        while pos < raw.len() {
            let remaining = raw.len() - pos;
            let code_len = if let Some(n) = self.match_codespace(&raw[pos..]) {
                n
            } else if !self.codespaces.is_empty() {
                if remaining < min_cs_len {
                    break;
                }
                1
            } else {
                self.pick_inferred_len(&raw[pos..], default_code_len)
            };

            if code_len == 0 || pos + code_len > raw.len() {
                break;
            }

            let code = bytes_to_u32(&raw[pos..pos + code_len]);
            if let Some(decoded) = self.lookup(code_len as u8, code) {
                out.push_str(&decoded);
            } else if code_len == 1 {
                if let Some(ch) = fallback_byte(raw[pos]) {
                    out.push(ch);
                }
            }
            pos += code_len;
        }
        out
    }

    fn match_codespace(&self, slice: &[u8]) -> Option<usize> {
        for target_len in 1u8..=4 {
            if slice.len() < target_len as usize {
                break;
            }
            if self
                .codespaces
                .iter()
                .any(|r| r.len == target_len && r.matches(slice))
            {
                return Some(target_len as usize);
            }
        }
        None
    }

    fn pick_inferred_len(&self, slice: &[u8], default_code_len: u8) -> usize {
        if self.inferred_lens.len() == 1 {
            let len = self.inferred_lens[0] as usize;
            return if slice.len() >= len { len } else { 0 };
        }
        for &len in &self.inferred_lens {
            let n = len as usize;
            if slice.len() >= n && self.has_mapping(len, bytes_to_u32(&slice[..n])) {
                return n;
            }
        }
        let fallback = (default_code_len as usize).clamp(1, 4);
        if slice.len() >= fallback {
            fallback
        } else {
            0
        }
    }

    fn has_mapping(&self, len: u8, code: u32) -> bool {
        if self.char_map.contains_key(&(len, code)) {
            return true;
        }
        self.ranges
            .iter()
            .any(|r| r.len == len && code >= r.start && code <= r.end)
    }

    fn lookup(&self, len: u8, code: u32) -> Option<String> {
        if let Some(s) = self.char_map.get(&(len, code)) {
            return Some(s.clone());
        }
        for range in self.ranges.iter().rev() {
            if range.len == len && code >= range.start && code <= range.end {
                return eval_bfrange(range, code);
            }
        }
        None
    }
}

#[derive(Debug, PartialEq, Eq)]
enum CMapToken<'a> {
    Hex(Vec<u8>),
    ArrayStart,
    ArrayEnd,
    Keyword(&'a [u8]),
    Name(&'a [u8]),
    Other,
}

fn is_cmap_delim_or_ws(b: u8) -> bool {
    b.is_ascii_whitespace()
        || matches!(
            b,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn tokenize_cmap(data: &[u8]) -> Vec<CMapToken<'_>> {
    let mut tokens = Vec::new();
    let mut i = 0usize;
    let n = data.len();

    while i < n {
        let b = data[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // PostScript / PDF comment until EOL
        if b == b'%' {
            while i < n && data[i] != b'\n' && data[i] != b'\r' {
                i += 1;
            }
            continue;
        }
        // Dictionary delimiters << and >>
        if b == b'<' && i + 1 < n && data[i + 1] == b'<' {
            tokens.push(CMapToken::Other);
            i += 2;
            continue;
        }
        if b == b'>' && i + 1 < n && data[i + 1] == b'>' {
            tokens.push(CMapToken::Other);
            i += 2;
            continue;
        }
        // Hex string <...>
        if b == b'<' {
            if let Some(rel_end) = data[i + 1..].iter().position(|&c| c == b'>') {
                let hex_slice = &data[i + 1..i + 1 + rel_end];
                if let Some(bytes) = decode_cmap_hex(hex_slice) {
                    tokens.push(CMapToken::Hex(bytes));
                } else {
                    tokens.push(CMapToken::Other);
                }
                i += rel_end + 2;
                continue;
            }
            // Unclosed `<` at EOF — stop cleanly
            break;
        }
        if b == b'>' {
            i += 1;
            continue;
        }
        if b == b'[' {
            tokens.push(CMapToken::ArrayStart);
            i += 1;
            continue;
        }
        if b == b']' {
            tokens.push(CMapToken::ArrayEnd);
            i += 1;
            continue;
        }
        // Literal string (...) — skip safely respecting escapes and nesting
        if b == b'(' {
            i += 1;
            let mut depth = 1usize;
            while i < n && depth > 0 {
                if data[i] == b'\\' && i + 1 < n {
                    i += 2;
                    continue;
                }
                if data[i] == b'(' {
                    depth += 1;
                } else if data[i] == b')' {
                    depth -= 1;
                }
                i += 1;
            }
            tokens.push(CMapToken::Other);
            continue;
        }
        // Name /Foo
        if b == b'/' {
            let start = i + 1;
            i = start;
            while i < n && !is_cmap_delim_or_ws(data[i]) {
                i += 1;
            }
            tokens.push(CMapToken::Name(&data[start..i]));
            continue;
        }
        // Other delimiter like { } )
        if is_cmap_delim_or_ws(b) {
            i += 1;
            continue;
        }
        // Keyword or number
        let start = i;
        while i < n && !is_cmap_delim_or_ws(data[i]) {
            i += 1;
        }
        tokens.push(CMapToken::Keyword(&data[start..i]));
    }

    tokens
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_cmap_hex(slice: &[u8]) -> Option<Vec<u8>> {
    let mut digits = Vec::with_capacity(slice.len());
    for &b in slice {
        if b.is_ascii_whitespace() {
            continue;
        }
        digits.push(hex_nibble(b)?);
    }
    let mut out = Vec::with_capacity(digits.len().div_ceil(2));
    let mut i = 0;
    while i < digits.len() {
        let hi = digits[i];
        let lo = if i + 1 < digits.len() {
            digits[i + 1]
        } else {
            0
        };
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

fn is_section_boundary_keyword(kw: &[u8]) -> bool {
    matches!(
        kw,
        b"begincodespacerange"
            | b"endcodespacerange"
            | b"beginbfchar"
            | b"endbfchar"
            | b"beginbfrange"
            | b"endbfrange"
            | b"endcmap"
    )
}

fn parse_codespace_section(
    tokens: &[CMapToken<'_>],
    mut idx: usize,
    out: &mut Vec<CodeSpaceRange>,
) -> usize {
    while idx < tokens.len() {
        match &tokens[idx] {
            CMapToken::Keyword(b"endcodespacerange") => return idx + 1,
            CMapToken::Keyword(kw) if is_section_boundary_keyword(kw) => return idx,
            CMapToken::Hex(lo) => {
                if let Some(CMapToken::Hex(hi)) = tokens.get(idx + 1) {
                    if !lo.is_empty()
                        && !hi.is_empty()
                        && lo.len() <= 4
                        && hi.len() <= 4
                        && out.len() < MAX_CODESPACE_RANGES
                    {
                        let len = lo.len().max(hi.len());
                        let mut lo_arr = [0u8; 4];
                        let mut hi_arr = [0u8; 4];
                        // Left-pad shorter slice with 0x00 if a quirky producer wrote `<00> <FFFF>`.
                        let lo_pad = len - lo.len();
                        let hi_pad = len - hi.len();
                        lo_arr[lo_pad..len].copy_from_slice(lo);
                        hi_arr[hi_pad..len].copy_from_slice(hi);
                        if (0..len).all(|k| lo_arr[k] <= hi_arr[k]) {
                            out.push(CodeSpaceRange {
                                len: len as u8,
                                lo: lo_arr,
                                hi: hi_arr,
                            });
                        }
                    }
                    idx += 2;
                } else {
                    idx += 1;
                }
            }
            _ => idx += 1,
        }
    }
    idx
}

fn parse_bfchar_section(
    tokens: &[CMapToken<'_>],
    mut idx: usize,
    char_map: &mut HashMap<(u8, u32), String>,
    seen_lens: &mut [bool; 5],
) -> usize {
    while idx < tokens.len() {
        match &tokens[idx] {
            CMapToken::Keyword(b"endbfchar") => return idx + 1,
            CMapToken::Keyword(kw) if is_section_boundary_keyword(kw) => return idx,
            CMapToken::Hex(src) => match tokens.get(idx + 1) {
                Some(CMapToken::Hex(dst)) => {
                    if (1..=4).contains(&src.len()) && char_map.len() < MAX_CMAP_EXPLICIT_ENTRIES {
                        let code = bytes_to_u32(src);
                        let text = decode_cmap_utf16be(dst);
                        char_map.insert((src.len() as u8, code), text);
                        seen_lens[src.len()] = true;
                    }
                    idx += 2;
                }
                Some(CMapToken::Name(_)) => {
                    // Rare PostScript glyph name destination — consume pair cleanly.
                    idx += 2;
                }
                Some(CMapToken::Keyword(kw)) if is_section_boundary_keyword(kw) => {
                    return idx + 1;
                }
                _ => {
                    idx += 1;
                }
            },
            _ => idx += 1,
        }
    }
    idx
}

fn parse_bfrange_section(
    tokens: &[CMapToken<'_>],
    mut idx: usize,
    char_map: &mut HashMap<(u8, u32), String>,
    ranges: &mut Vec<BfRange>,
    seen_lens: &mut [bool; 5],
) -> usize {
    while idx < tokens.len() {
        match &tokens[idx] {
            CMapToken::Keyword(b"endbfrange") => return idx + 1,
            CMapToken::Keyword(kw) if is_section_boundary_keyword(kw) => return idx,
            CMapToken::Hex(lo) => {
                let Some(CMapToken::Hex(hi)) = tokens.get(idx + 1) else {
                    idx += 1;
                    continue;
                };
                match tokens.get(idx + 2) {
                    // Sequential form: <lo> <hi> <dstStart>
                    Some(CMapToken::Hex(dst_start)) => {
                        if (1..=4).contains(&lo.len())
                            && lo.len() == hi.len()
                            && !dst_start.is_empty()
                            && ranges.len() < MAX_CMAP_RANGES
                        {
                            let start = bytes_to_u32(lo);
                            let end = bytes_to_u32(hi);
                            if start <= end {
                                ranges.push(BfRange {
                                    len: lo.len() as u8,
                                    start,
                                    end,
                                    dst_bytes: dst_start.clone(),
                                });
                                seen_lens[lo.len()] = true;
                            }
                        }
                        idx += 3;
                    }
                    // Array form: <lo> <hi> [ <dst0> <dst1> ... ]
                    Some(CMapToken::ArrayStart) => {
                        let valid_bounds = (1..=4).contains(&lo.len()) && lo.len() == hi.len();
                        let start = if valid_bounds { bytes_to_u32(lo) } else { 0 };
                        let end = if valid_bounds { bytes_to_u32(hi) } else { 0 };
                        if valid_bounds && start <= end {
                            seen_lens[lo.len()] = true;
                        }
                        idx += 3;
                        let mut offset = 0u32;
                        while idx < tokens.len() {
                            match &tokens[idx] {
                                CMapToken::ArrayEnd => {
                                    idx += 1;
                                    break;
                                }
                                CMapToken::Keyword(kw) if is_section_boundary_keyword(kw) => {
                                    break;
                                }
                                CMapToken::Hex(dst) => {
                                    if valid_bounds
                                        && start <= end
                                        && char_map.len() < MAX_CMAP_EXPLICIT_ENTRIES
                                    {
                                        if let Some(code) = start.checked_add(offset) {
                                            if code <= end {
                                                char_map.insert(
                                                    (lo.len() as u8, code),
                                                    decode_cmap_utf16be(dst),
                                                );
                                            }
                                        }
                                    }
                                    offset = offset.saturating_add(1);
                                    idx += 1;
                                }
                                _ => {
                                    offset = offset.saturating_add(1);
                                    idx += 1;
                                }
                            }
                        }
                    }
                    Some(CMapToken::Keyword(kw)) if is_section_boundary_keyword(kw) => {
                        return idx + 2;
                    }
                    _ => {
                        idx += 2;
                    }
                }
            }
            _ => idx += 1,
        }
    }
    idx
}

fn bytes_to_u32(bytes: &[u8]) -> u32 {
    let mut val = 0u32;
    for &b in bytes.iter().take(4) {
        val = (val << 8) | u32::from(b);
    }
    val
}

/// Decode a CMap UTF-16BE destination byte string into a Rust `String`.
/// Handles BMP characters, multi-character ligatures, and UTF-16BE surrogate pairs.
/// Strips NUL (`U+0000`) sentinels and skips unpaired surrogates without panicking.
fn decode_cmap_utf16be(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        return String::new();
    }
    if bytes.len() == 1 {
        let b = bytes[0];
        return if b == 0 {
            String::new()
        } else {
            char::from(b).to_string()
        };
    }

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

/// Evaluate a sequential `beginbfrange` entry `<start> <end> <dst_bytes>` at `code`.
fn eval_bfrange(range: &BfRange, code: u32) -> Option<String> {
    let offset = code.checked_sub(range.start)?;
    let dst = &range.dst_bytes;
    if dst.is_empty() {
        return None;
    }

    // Non-standard 1-byte destination
    if dst.len() == 1 {
        let val = u32::from(dst[0]).checked_add(offset)?;
        let ch = char::from_u32(val)?;
        return if ch == '\0' {
            Some(String::new())
        } else {
            Some(ch.to_string())
        };
    }

    // UTF-16BE surrogate pair destination (4 bytes: high surrogate + low surrogate)
    if dst.len() == 4 {
        let hi = u16::from_be_bytes([dst[0], dst[1]]);
        let lo = u16::from_be_bytes([dst[2], dst[3]]);
        if (0xD800..=0xDBFF).contains(&hi) && (0xDC00..=0xDFFF).contains(&lo) {
            let base = 0x10000u32 + ((u32::from(hi - 0xD800) << 10) | u32::from(lo - 0xDC00));
            let target = base.checked_add(offset)?;
            let ch = char::from_u32(target)?;
            return Some(ch.to_string());
        }
    }

    // Standard UTF-16BE BMP character or multi-code-unit ligature: increment last u16 code unit.
    let mut units: Vec<u16> = dst
        .chunks_exact(2)
        .map(|c| u16::from_be_bytes([c[0], c[1]]))
        .collect();
    let last = units.last_mut()?;
    let incremented = u32::from(*last).checked_add(offset)?;
    if incremented > 0xFFFF {
        return None;
    }
    *last = incremented as u16;

    let mut out = String::with_capacity(units.len());
    for ch in char::decode_utf16(units).flatten() {
        if ch != '\0' {
            out.push(ch);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_bfchar_umlauts_euro_ligatures_and_surrogates() {
        let cmap_stream = br#"
/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
/CMapName /Adobe-Identity-UCS def
/CMapType 2 def
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
11 beginbfchar
<0001> <00E4> % a-umlaut
<0002> <00F6>
<0003> <00FC>
<0004> <00C4>
<0005> <00D6>
<0006> <00DC>
<0007> <00DF>
<0008> <20AC>
<0009> <00660069>
<000A> <00660066006C>
<000B> <D83DDE00>
endbfchar
1 beginbfchar
<000C> <0000>
endbfchar
endcmap
"#;
        let cmap = ToUnicodeCMap::parse(cmap_stream);
        assert!(!cmap.is_empty());

        let raw: Vec<u8> = [
            0x0001u16, 0x0002, 0x0003, 0x0004, 0x0005, 0x0006, 0x0007, 0x0008, 0x0009, 0x000A,
            0x000B, 0x000C,
        ]
        .iter()
        .flat_map(|g| g.to_be_bytes())
        .collect();
        assert_eq!(cmap.decode(&raw, 2), "äöüÄÖÜß€fiffl\u{1F600}");
    }

    #[test]
    fn parses_bfrange_sequential_and_array_and_surrogate_range() {
        let cmap_stream = br#"
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
3 beginbfrange
<0010> <0019> <0030>
<0020> <0023> [<0044><0045><00660069><20AC>]
<0040> <0042> <D835DC00>
endbfrange
"#;
        let cmap = ToUnicodeCMap::parse(cmap_stream);
        // Sequential digits 0..9
        let digits: Vec<u8> = (0x0010u16..=0x0019).flat_map(u16::to_be_bytes).collect();
        assert_eq!(cmap.decode(&digits, 2), "0123456789");

        // Array form with zero whitespace between hex elements + ligature + Euro
        let arr: Vec<u8> = [0x0020u16, 0x0021, 0x0022, 0x0023]
            .iter()
            .flat_map(|g| g.to_be_bytes())
            .collect();
        assert_eq!(cmap.decode(&arr, 2), "DEfi€");

        // Surrogate-pair sequential range (U+1D400..=U+1D402: Mathematical Bold A, B, C)
        let math: Vec<u8> = [0x0040u16, 0x0041, 0x0042]
            .iter()
            .flat_map(|g| g.to_be_bytes())
            .collect();
        assert_eq!(cmap.decode(&math, 2), "\u{1D400}\u{1D401}\u{1D402}");
    }

    #[test]
    fn handles_variable_length_codespace_and_missing_codespace() {
        // Mixed 1-byte and 2-byte codespace
        let mixed = br#"
2 begincodespacerange
<00> <7F>
<8140> <9FFC>
endcodespacerange
1 beginbfchar
<41> <0041>
<8140> <20AC>
endbfchar
"#;
        let cmap = ToUnicodeCMap::parse(mixed);
        assert_eq!(cmap.decode(&[0x41, 0x81, 0x40, 0x41], 2), "A€A");

        // Missing codespacerange: infers 2-byte code length from bfchar keys
        let no_cs = br#"
2 beginbfchar
<0005> <0044>
<0006> <0045>
endbfchar
"#;
        let cmap2 = ToUnicodeCMap::parse(no_cs);
        assert_eq!(cmap2.decode(&[0x00, 0x05, 0x00, 0x06], 2), "DE");
    }

    #[test]
    fn malformed_truncated_and_huge_dos_bfrange_never_panics_or_ooms() {
        let huge = br#"
1 begincodespacerange
<00000000> <FFFFFFFF>
endcodespacerange
1 beginbfrange
<00000000> <FFFFFFFF> <0020>
endbfrange
"#;
        let cmap = ToUnicodeCMap::parse(huge);
        assert_eq!(cmap.decode(&[0x00, 0x00, 0x00, 0x21], 4), "A");

        let garbage_cases: &[&[u8]] = &[
            b"",
            b"beginbfchar <0001> <0041",
            b"beginbfrange <0005> <0001> <0041> endbfrange",
            b"beginbfrange <0001> <0005> [<0041> <ZZZZ> (str)",
            b"begincodespacerange <FFFF> <0000> endcodespacerange",
            b"beginbfchar <0001> <D800> <0002> <DC00> <0003> <123> endbfchar",
            b"\xff\xfe\x00\x01<<<<[[[(((%%%beginbfchar",
        ];
        for case in garbage_cases {
            let c = ToUnicodeCMap::parse(case);
            let _ = c.decode(&[0x00, 0x01, 0x00, 0x02, 0xFF], 2);
        }
    }
}
