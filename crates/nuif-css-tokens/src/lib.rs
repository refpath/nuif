#![doc = "Retentive CSS custom-property token profile (`nuif-css-tokens-0`) over RFC 0015 token collections."]

mod analyze;
mod scan;
mod sync;
mod value;

use nuif_adapter::{
    AdapterReport, ImportedSource, RetentiveSource, SourceEdit, SynchronizedSource,
};
use nuif_core::{Document, EntityId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use thiserror::Error;

pub use sync::synchronize_sources;
pub use value::{CssValue, Unit, css_value_text, literal_text, parse_css_value, parse_literal};

pub const PROFILE_NAME: &str = "nuif-css-tokens-0";
pub const SOURCE_FORMAT: &str = "css-custom-properties";
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
pub const MAX_SOURCES: usize = 16;
pub const MAX_TOKENS: usize = 4_096;
pub const MAX_SCOPES: usize = 64;
pub const MAX_BLOCK_DEPTH: usize = 64;

/// One collection produced by the profile.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CollectionProfile {
    pub name: String,
    /// Ordered collection modes; the first is the default mode.
    pub modes: Vec<String>,
}

/// One top-level rule prelude (a selector such as `.dark`, or an at-rule
/// prelude such as `@theme`), the collection its declarations belong to and
/// the mode they define.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ModeScope {
    pub selector: String,
    /// Collection name; `None` names the first collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    /// `None` declares a base scope whose values apply to every mode of the
    /// collection without a mode-specific declaration later in cascade order.
    pub mode: Option<String>,
}

/// Declared mapping from CSS scopes to token collections.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CssTokenProfile {
    pub collections: Vec<CollectionProfile>,
    pub scopes: Vec<ModeScope>,
    /// Pixels per `rem`; `rem` values are unsupported when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_font_size_px: Option<f64>,
    /// Token names (exact, or a prefix ending in `*`) whose non-alias values
    /// import as `string` tokens holding the exact declaration text, for
    /// values without a typed form in this profile such as durations, easing
    /// functions, font stacks and shadows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub string_tokens: Vec<String>,
}

impl CssTokenProfile {
    /// Whether `name` matches a `string_tokens` pattern.
    #[must_use]
    pub fn is_string_token(&self, name: &str) -> bool {
        self.string_tokens.iter().any(|pattern| {
            pattern
                .strip_suffix('*')
                .map_or(pattern == name, |prefix| name.starts_with(prefix))
        })
    }
}

/// One named stylesheet. Later sources follow earlier ones in cascade order.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CssSource {
    pub name: String,
    pub text: String,
}

/// Sources, the document they import to, and one report per source.
#[derive(Clone, Debug, PartialEq)]
pub struct RetainedSources {
    pub sources: Vec<CssSource>,
    pub document: Document,
    pub reports: Vec<AdapterReport>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedSources {
    pub document: Document,
    pub retained: RetainedSources,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SynchronizedSources {
    pub sources: Vec<CssSource>,
    /// Edits per source, in source order.
    pub edits: Vec<Vec<SourceEdit>>,
    pub reports: Vec<AdapterReport>,
    /// Ids of new tokens in the edited document → ids the CSS assigns them.
    pub remapped: BTreeMap<EntityId, EntityId>,
}

#[derive(Clone, Debug, Error)]
pub enum AdapterError {
    #[error("source exceeds the {MAX_SOURCE_BYTES}-byte CSS token profile limit")]
    SourceTooLarge,
    #[error("CSS sources are invalid: {0}")]
    InvalidSources(String),
    #[error("CSS token profile declaration is invalid: {0}")]
    InvalidProfile(String),
    #[error("CSS syntax is outside the bounded scanner at byte {offset}: {reason}")]
    Syntax { offset: usize, reason: String },
    #[error("sources declare more than {MAX_TOKENS} mapped tokens")]
    TooManyTokens,
    #[error("imported document is invalid: {0}")]
    InvalidDocument(String),
    #[error("retained CSS no longer imports to the retained document")]
    StaleSource,
    #[error("edited document contains a change outside this profile: {0}")]
    UnsupportedChange(String),
    #[error("value for {pointer} has no exact CSS representation in this profile")]
    UnrepresentableValue { pointer: String },
    #[error("synchronized CSS did not import to the edited document")]
    SynchronizationMismatch,
    #[error("canonical hashing failed: {0}")]
    Canonical(String),
}

/// Stable identity derived from the profile, collection and a name.
#[must_use]
pub fn derived_id(parts: &[&str]) -> EntityId {
    let mut hasher = Sha256::new();
    hasher.update(PROFILE_NAME.as_bytes());
    for part in parts {
        hasher.update([0]);
        hasher.update(part.as_bytes());
    }
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    EntityId::new(u128::from_be_bytes(bytes).max(1))
}

/// Imports the declared custom properties of `sources` as one token collection.
///
/// For each token and mode, the governing declaration is the last
/// mode-specific declaration, else the last base declaration, in cascade order
/// (source order, then byte offset). Values outside the profile, tokens
/// without a value in some mode, same-source duplicates, mode declarations
/// that precede the base declaration, and aliases to unsupported tokens are
/// not imported; each produces an `unsupported` fidelity entry and its bytes
/// are retained. `var(--x, fallback)` whose `--x` is declared nowhere in the
/// sources imports the fallback with an `approximated` entry.
///
/// # Errors
///
/// Rejects an invalid profile or source list, oversized or unscannable input,
/// more than [`MAX_TOKENS`] tokens and an invalid resulting document.
pub fn import_sources(
    sources: &[CssSource],
    profile: &CssTokenProfile,
) -> Result<ImportedSources, AdapterError> {
    let analysis = analyze::analyze(sources, profile)?;
    let reports = analysis.reports(sources)?;
    Ok(ImportedSources {
        document: analysis.document.clone(),
        retained: RetainedSources {
            sources: sources.to_vec(),
            document: analysis.document,
            reports,
        },
    })
}

/// Single-source form of [`import_sources`].
///
/// # Errors
///
/// As [`import_sources`].
pub fn import_source(
    source: &str,
    profile: &CssTokenProfile,
) -> Result<ImportedSource, AdapterError> {
    let imported = import_sources(
        &[CssSource {
            name: "source".to_owned(),
            text: source.to_owned(),
        }],
        profile,
    )?;
    let report = imported
        .retained
        .reports
        .into_iter()
        .next()
        .ok_or(AdapterError::SynchronizationMismatch)?;
    Ok(ImportedSource {
        document: imported.document.clone(),
        retentive: RetentiveSource {
            source: source.to_owned(),
            document: imported.document,
            report,
        },
    })
}

/// Single-source form of [`synchronize_sources`]. New-token id remapping is
/// applied but not returned; use [`synchronize_sources`] to obtain it.
///
/// # Errors
///
/// As [`synchronize_sources`].
pub fn synchronize(
    retained: &RetentiveSource,
    edited: &Document,
    profile: &CssTokenProfile,
) -> Result<SynchronizedSource, AdapterError> {
    let sources = RetainedSources {
        sources: vec![CssSource {
            name: "source".to_owned(),
            text: retained.source.clone(),
        }],
        document: retained.document.clone(),
        reports: vec![retained.report.clone()],
    };
    let synchronized = synchronize_sources(&sources, edited, profile)?;
    let source = synchronized
        .sources
        .into_iter()
        .next()
        .ok_or(AdapterError::SynchronizationMismatch)?;
    Ok(SynchronizedSource {
        source: source.text,
        edits: synchronized.edits.into_iter().next().unwrap_or_default(),
        report: synchronized
            .reports
            .into_iter()
            .next()
            .ok_or(AdapterError::SynchronizationMismatch)?,
    })
}

#[cfg(test)]
mod tests;
