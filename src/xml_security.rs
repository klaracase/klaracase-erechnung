// SPDX-License-Identifier: AGPL-3.0-only OR LicenseRef-Klaracase-Commercial

use std::sync::OnceLock;

use regex::bytes::Regex as BytesRegex;
use roxmltree::{Document, Node, ParsingOptions};

use crate::types::ValidationError;

/// Maximum allowed XML byte size (10 MB) to prevent memory exhaustion / DoS.
pub const MAX_XML_BYTES: usize = 10_000_000;

/// Reject empty, oversized (>10 MB), or DTD/ENTITY-containing XML payloads BEFORE parsing.
pub fn validate_xml_safety(xml_bytes: &[u8]) -> Result<&str, ValidationError> {
    if xml_bytes.is_empty() {
        return Err(ValidationError::EmptyInput);
    }
    if xml_bytes.len() > MAX_XML_BYTES {
        return Err(ValidationError::PayloadTooLarge {
            actual_bytes: xml_bytes.len(),
            max_bytes: MAX_XML_BYTES,
        });
    }

    static UNSAFE_XML_RE: OnceLock<BytesRegex> = OnceLock::new();
    let re = UNSAFE_XML_RE.get_or_init(|| {
        BytesRegex::new(r"(?i)<!\s*(?:DOCTYPE|ENTITY)\b").expect("valid unsafe xml regex")
    });
    if re.is_match(xml_bytes) {
        return Err(ValidationError::UnsafeXmlDeclaration);
    }

    let utf8 =
        std::str::from_utf8(xml_bytes).map_err(|e| ValidationError::InvalidUtf8(e.to_string()))?;
    // Strip UTF-8 BOM if present
    Ok(utf8.strip_prefix('\u{feff}').unwrap_or(utf8))
}

/// Safely parse XML with `roxmltree` after running `validate_xml_safety`.
/// `allow_dtd` is explicitly `false` as defense-in-depth.
pub fn safe_parse_xml(xml_bytes: &[u8]) -> Result<Document<'_>, ValidationError> {
    let xml_str = validate_xml_safety(xml_bytes)?;
    let opts = ParsingOptions {
        allow_dtd: false,
        ..ParsingOptions::default()
    };
    Document::parse_with_options(xml_str, opts)
        .map_err(|e| ValidationError::XmlParseError(e.to_string()))
}

/// Namespace-agnostic path search returning all matching element nodes.
pub fn find_nodes<'a, 'input>(
    root: Node<'a, 'input>,
    path_names: &[&str],
) -> Vec<Node<'a, 'input>> {
    let mut cur = vec![root];
    for &target in path_names {
        let mut next = Vec::new();
        for node in cur {
            for child in node.children() {
                if child.is_element() && child.tag_name().name() == target {
                    next.push(child);
                }
            }
        }
        cur = next;
        if cur.is_empty() {
            return Vec::new();
        }
    }
    cur
}

/// Return trimmed direct text of an element node, if non-empty.
pub fn node_text(node: Node<'_, '_>) -> Option<String> {
    if let Some(t) = node.text() {
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    // Fallback: concatenate direct text children (handles XML comments splitting text)
    let mut combined = String::new();
    for ch in node.children() {
        if ch.is_text() {
            if let Some(t) = ch.text() {
                combined.push_str(t);
            }
        }
    }
    let trimmed = combined.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

/// Namespace-agnostic path search returning first non-empty trimmed text.
pub fn find_text(root: Node<'_, '_>, path_names: &[&str]) -> Option<String> {
    for node in find_nodes(root, path_names) {
        if let Some(text) = node_text(node) {
            return Some(text);
        }
    }
    None
}
