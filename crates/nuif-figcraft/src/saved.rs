//! Bindings and instance sources read from a saved `.figcraft` file.
//!
//! `node.get` does not report which layer a component property drives nor
//! which main-component layer an instance child copies. The saved file, a
//! zip whose `document.json` has `format: "figcraft"` and `version: 1`,
//! records both (`prop_refs`, `source`). This reader extracts only those two
//! fields, within fixed bounds, and refuses other formats and versions.

use crate::AdapterError;
use serde_json::Value;
use std::collections::BTreeMap;
use std::io::{Cursor, Read as _};

/// Largest saved archive the reader opens.
pub const MAX_SAVED_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;
/// Largest `document.json` the reader inflates.
pub const MAX_SAVED_DOCUMENT_BYTES: u64 = 64 * 1024 * 1024;
/// The one saved-document version this reader understands.
pub const SAVED_DOCUMENT_VERSION: u64 = 1;

/// Facts from a saved file that `node.get` does not report, keyed by layer id:
/// component bindings, instance sources and explicit variable modes.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SavedSupplement {
    /// Layer id to `{field: property name}`; fields are `characters`,
    /// `visible` and `mainComponent`.
    pub bindings: BTreeMap<String, BTreeMap<String, String>>,
    /// Instance child layer id to the main-component layer it copies.
    pub sources: BTreeMap<String, String>,
    /// Layer id to its explicit variable modes (`var_modes`): collection id
    /// to mode id. `node.get` does not report them.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub modes: BTreeMap<String, BTreeMap<String, String>>,
}

/// Reads the supplement from `.figcraft` archive bytes.
///
/// # Errors
///
/// Rejects oversized archives, archives without `document.json`, inflated
/// documents above the bound, and other formats or versions.
pub fn read_saved_supplement(archive: &[u8]) -> Result<SavedSupplement, AdapterError> {
    if archive.len() > MAX_SAVED_ARCHIVE_BYTES {
        return Err(AdapterError::SnapshotTooLarge);
    }
    let invalid = |reason: String| AdapterError::InvalidSnapshot(reason);
    let mut zip = zip::ZipArchive::new(Cursor::new(archive))
        .map_err(|error| invalid(format!("saved file is not a zip archive: {error}")))?;
    let entry = zip
        .by_name("document.json")
        .map_err(|_| invalid("saved file has no document.json".to_owned()))?;
    if entry.size() > MAX_SAVED_DOCUMENT_BYTES {
        return Err(AdapterError::SnapshotTooLarge);
    }
    let mut bytes = Vec::new();
    entry
        .take(MAX_SAVED_DOCUMENT_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| invalid(format!("document.json cannot be inflated: {error}")))?;
    if bytes.len() as u64 > MAX_SAVED_DOCUMENT_BYTES {
        return Err(AdapterError::SnapshotTooLarge);
    }
    parse_saved_document(&bytes)
}

/// Reads the supplement from `document.json` bytes.
///
/// # Errors
///
/// Rejects malformed JSON and other formats or versions.
pub fn parse_saved_document(bytes: &[u8]) -> Result<SavedSupplement, AdapterError> {
    let document: Value = serde_json::from_slice(bytes)
        .map_err(|error| AdapterError::SnapshotSyntax(error.to_string()))?;
    if document.get("format").and_then(Value::as_str) != Some("figcraft")
        || document.get("version").and_then(Value::as_u64) != Some(SAVED_DOCUMENT_VERSION)
    {
        return Err(AdapterError::InvalidSnapshot(format!(
            "saved document is not format \"figcraft\" version {SAVED_DOCUMENT_VERSION}"
        )));
    }
    let nodes = document
        .get("nodes")
        .and_then(Value::as_object)
        .ok_or_else(|| AdapterError::InvalidSnapshot("saved document has no nodes".to_owned()))?;
    let mut supplement = SavedSupplement::default();
    for (id, node) in nodes {
        if let Some(references) = node.get("prop_refs").and_then(Value::as_object) {
            let fields: BTreeMap<String, String> = references
                .iter()
                .filter_map(|(field, name)| Some((field.clone(), name.as_str()?.to_owned())))
                .collect();
            if !fields.is_empty() {
                supplement.bindings.insert(id.clone(), fields);
            }
        }
        if let Some(modes) = node.get("var_modes").and_then(Value::as_object) {
            let modes: BTreeMap<String, String> = modes
                .iter()
                .filter_map(|(collection, mode)| {
                    Some((collection.clone(), mode.as_str()?.to_owned()))
                })
                .collect();
            if !modes.is_empty() {
                supplement.modes.insert(id.clone(), modes);
            }
        }
        if let Some(source) = node.get("source").and_then(Value::as_u64) {
            supplement.sources.insert(id.clone(), source.to_string());
        }
    }
    Ok(supplement)
}
