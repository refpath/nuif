#![doc = "Retentive CSS custom-property token profile (`nuif-css-tokens-0`) over RFC 0015 token collections."]

mod scan;
mod value;

use nuif_adapter::{
    AdapterReport, CorrespondenceRecord, CorrespondenceTarget, FidelityEntry, ImportedSource,
    RetentiveSource, SourceEdit, SourceSpan, SynchronizedSource, apply_scalar_edits,
};
use nuif_core::{
    CollectionToken, Document, EntityId, Fidelity, PropertyValue, Severity, Token, TokenCollection,
    TokenMode, TokenType, validate,
};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub use value::{css_value_text, parse_css_value};

pub const PROFILE_NAME: &str = "nuif-css-tokens-0";
pub const SOURCE_FORMAT: &str = "css-custom-properties";
pub const MAX_SOURCE_BYTES: usize = 1024 * 1024;
pub const MAX_TOKENS: usize = 4_096;
pub const MAX_SCOPES: usize = 64;
pub const MAX_BLOCK_DEPTH: usize = 64;

/// One top-level rule selector whose custom properties define one mode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ModeScope {
    pub selector: String,
    pub mode: String,
}

/// Declared mapping from CSS rule scopes to one token collection.
///
/// The first scope's mode is the collection default. Several selectors may
/// name the same mode.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CssTokenProfile {
    pub collection: String,
    pub scopes: Vec<ModeScope>,
}

#[derive(Clone, Debug, Error)]
pub enum AdapterError {
    #[error("source exceeds the {MAX_SOURCE_BYTES}-byte CSS token profile limit")]
    SourceTooLarge,
    #[error("CSS token profile declaration is invalid: {0}")]
    InvalidProfile(String),
    #[error("CSS syntax is outside the bounded scanner at byte {offset}: {reason}")]
    Syntax { offset: usize, reason: String },
    #[error("source declares more than {MAX_TOKENS} mapped tokens")]
    TooManyTokens,
    #[error("imported document is invalid: {0}")]
    InvalidDocument(String),
    #[error("retained CSS no longer imports to the retained document")]
    StaleSource,
    #[error("edited document changes {issues} items without source correspondence")]
    UnmappedChanges {
        issues: usize,
        report: Box<AdapterReport>,
    },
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

struct Slot {
    token: EntityId,
    mode: EntityId,
    span: SourceSpan,
}

/// Imports the declared custom properties as one typed token collection.
///
/// Values outside the profile, tokens without a default-mode value, tokens
/// declared twice in one mode and aliases to unsupported tokens are not
/// imported; each produces an `unsupported` fidelity entry and its source bytes
/// are retained.
///
/// # Errors
///
/// Rejects oversized or structurally unscannable input, an invalid profile
/// declaration, more than [`MAX_TOKENS`] tokens and an invalid resulting
/// document (for example an alias cycle).
#[expect(
    clippy::too_many_lines,
    reason = "the import stages stay in one function so each fidelity outcome is auditable"
)]
pub fn import_source(
    source: &str,
    profile: &CssTokenProfile,
) -> Result<ImportedSource, AdapterError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(AdapterError::SourceTooLarge);
    }
    let modes = profile_modes(profile)?;
    let collection_id = derived_id(&["collection", &profile.collection]);
    let mode_ids: Vec<EntityId> = modes
        .iter()
        .map(|mode| derived_id(&["mode", &profile.collection, mode]))
        .collect();
    let scope_modes: BTreeMap<String, usize> = profile
        .scopes
        .iter()
        .filter_map(|scope| {
            modes
                .iter()
                .position(|mode| *mode == scope.mode)
                .map(|index| (scan::normalize_selector(&scope.selector), index))
        })
        .collect();

    let scanned = scan::scan(source, &scope_modes)?;
    let mut unsupported: BTreeMap<String, String> = BTreeMap::new();
    for (name, reason) in scanned.rejected {
        unsupported.entry(name).or_insert(reason);
    }

    // name -> mode index -> (raw value, span)
    let mut declared: Declared = BTreeMap::new();
    let mut aliases: Aliases = BTreeMap::new();
    for declaration in scanned.declarations {
        let raw = &source[declaration.value.start..declaration.value.end];
        let duplicate = declared
            .get(&declaration.name)
            .is_some_and(|modes| modes.contains_key(&declaration.mode))
            || aliases
                .get(&declaration.name)
                .is_some_and(|modes| modes.contains_key(&declaration.mode));
        if duplicate {
            unsupported
                .entry(declaration.name.clone())
                .or_insert_with(|| "declared more than once for one mode".to_owned());
            continue;
        }
        match value::parse_css_value(raw) {
            Some(value::CssValue::Literal(literal, token_type)) => {
                declared
                    .entry(declaration.name)
                    .or_default()
                    .insert(declaration.mode, (literal, token_type, declaration.value));
            }
            Some(value::CssValue::Alias(target)) => {
                aliases
                    .entry(declaration.name)
                    .or_default()
                    .insert(declaration.mode, (target, declaration.value));
            }
            None => {
                unsupported
                    .entry(declaration.name)
                    .or_insert_with(|| format!("value `{raw}` is outside {PROFILE_NAME}"));
            }
        }
    }

    let names: BTreeSet<String> = declared.keys().chain(aliases.keys()).cloned().collect();
    if names.len() > MAX_TOKENS {
        return Err(AdapterError::TooManyTokens);
    }
    for name in &names {
        let has_default = declared
            .get(name)
            .is_some_and(|modes| modes.contains_key(&0))
            || aliases
                .get(name)
                .is_some_and(|modes| modes.contains_key(&0));
        if !has_default {
            unsupported
                .entry(name.clone())
                .or_insert_with(|| "no value in the default mode scope".to_owned());
        }
    }

    let types = infer_types(&names, &declared, &aliases, &mut unsupported);

    let mut document = Document::empty(derived_id(&["document", &profile.collection]));
    let mut members = BTreeMap::new();
    let mut slots = Vec::new();
    for name in names.iter().filter(|name| !unsupported.contains_key(*name)) {
        let id = derived_id(&["token", &profile.collection, name]);
        let token_type = types[name];
        let mut values: BTreeMap<usize, (PropertyValue, SourceSpan)> = declared
            .get(name)
            .into_iter()
            .flatten()
            .map(|(mode, (value, _, span))| (*mode, (value.clone(), *span)))
            .collect();
        for (mode, (target, span)) in aliases.get(name).into_iter().flatten() {
            let target_id = derived_id(&["token", &profile.collection, target]);
            values.insert(*mode, (PropertyValue::Token(target_id), *span));
        }
        let Some((default_value, default_span)) = values.remove(&0) else {
            continue;
        };
        slots.push(Slot {
            token: id,
            mode: mode_ids[0],
            span: default_span,
        });
        let mut mode_values = BTreeMap::new();
        for (mode, (value, span)) in values {
            slots.push(Slot {
                token: id,
                mode: mode_ids[mode],
                span,
            });
            mode_values.insert(mode_ids[mode], value);
        }
        document.tokens.insert(
            id,
            Token {
                id,
                name: name.clone(),
                value: default_value,
            },
        );
        members.insert(
            id,
            CollectionToken {
                token_type,
                mode_values,
            },
        );
    }
    if !members.is_empty() {
        document.token_collections.insert(
            collection_id,
            TokenCollection {
                id: collection_id,
                name: profile.collection.clone(),
                modes: modes
                    .iter()
                    .zip(&mode_ids)
                    .map(|(name, id)| TokenMode {
                        id: *id,
                        name: name.clone(),
                    })
                    .collect(),
                default_mode: mode_ids[0],
                tokens: members,
            },
        );
    }
    document.normalize_schema_version();
    let errors: Vec<String> = validate(&document)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect();
    if !errors.is_empty() {
        return Err(AdapterError::InvalidDocument(errors.join(",")));
    }

    let report = report(&document, &slots, &unsupported, collection_id, mode_ids[0])?;
    Ok(ImportedSource {
        document: document.clone(),
        retentive: RetentiveSource {
            source: source.to_owned(),
            document,
            report,
        },
    })
}

fn profile_modes(profile: &CssTokenProfile) -> Result<Vec<String>, AdapterError> {
    if profile.collection.trim().is_empty() {
        return Err(AdapterError::InvalidProfile(
            "collection name is empty".to_owned(),
        ));
    }
    if profile.scopes.is_empty() || profile.scopes.len() > MAX_SCOPES {
        return Err(AdapterError::InvalidProfile(format!(
            "between 1 and {MAX_SCOPES} scopes are required"
        )));
    }
    let mut modes: Vec<String> = Vec::new();
    let mut selectors = BTreeSet::new();
    for scope in &profile.scopes {
        let selector = scan::normalize_selector(&scope.selector);
        if selector.is_empty() || scope.mode.trim().is_empty() {
            return Err(AdapterError::InvalidProfile(
                "scope selector and mode must be non-empty".to_owned(),
            ));
        }
        if !selectors.insert(selector) {
            return Err(AdapterError::InvalidProfile(format!(
                "selector `{}` is declared twice",
                scope.selector
            )));
        }
        if !modes.contains(&scope.mode) {
            modes.push(scope.mode.clone());
        }
    }
    Ok(modes)
}

type Declared = BTreeMap<String, BTreeMap<usize, (PropertyValue, TokenType, SourceSpan)>>;
type Aliases = BTreeMap<String, BTreeMap<usize, (String, SourceSpan)>>;

fn infer_types(
    names: &BTreeSet<String>,
    declared: &Declared,
    aliases: &Aliases,
    unsupported: &mut BTreeMap<String, String>,
) -> BTreeMap<String, TokenType> {
    let mut types: BTreeMap<String, TokenType> = BTreeMap::new();
    for name in names {
        if let Some((_, token_type, _)) = declared.get(name).and_then(|modes| modes.get(&0)) {
            types.insert(name.clone(), *token_type);
        }
    }
    // Alias tokens take the type of their default-mode target chain.
    for _ in 0..=nuif_core::PROFILE0_MAX_TOKEN_ALIAS_DEPTH {
        let mut changed = false;
        for name in names {
            if types.contains_key(name) {
                continue;
            }
            if let Some(target_type) = aliases
                .get(name)
                .and_then(|modes| modes.get(&0))
                .and_then(|(target, _)| types.get(target))
            {
                types.insert(name.clone(), *target_type);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Propagate unsupported status through aliases and check per-mode types.
    loop {
        let mut changed = false;
        for name in names {
            if unsupported.contains_key(name) {
                continue;
            }
            let Some(token_type) = types.get(name).copied() else {
                unsupported.insert(
                    name.clone(),
                    "alias does not resolve to a supported literal".to_owned(),
                );
                changed = true;
                continue;
            };
            let literal_mismatch = declared
                .get(name)
                .into_iter()
                .flatten()
                .any(|(_, (_, literal_type, _))| *literal_type != token_type);
            let alias_problem =
                aliases
                    .get(name)
                    .into_iter()
                    .flatten()
                    .find_map(|(_, (target, _))| {
                        if !names.contains(target) {
                            Some(format!("alias target --{target} is not a mapped token"))
                        } else if unsupported.contains_key(target) {
                            Some(format!("alias target --{target} is unsupported"))
                        } else if types.get(target) != Some(&token_type) {
                            Some(format!("alias target --{target} has a different type"))
                        } else {
                            None
                        }
                    });
            if literal_mismatch {
                unsupported.insert(name.clone(), "mode values have different types".to_owned());
                changed = true;
            } else if let Some(reason) = alias_problem {
                unsupported.insert(name.clone(), reason);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    types
}

fn slot_pointer(
    collection: EntityId,
    default_mode: EntityId,
    token: EntityId,
    mode: EntityId,
) -> String {
    if mode == default_mode {
        format!("/tokens/{token}/value")
    } else {
        format!("/token_collections/{collection}/tokens/{token}/mode_values/{mode}")
    }
}

fn report(
    document: &Document,
    slots: &[Slot],
    unsupported: &BTreeMap<String, String>,
    collection: EntityId,
    default_mode: EntityId,
) -> Result<AdapterReport, AdapterError> {
    let mut fidelity = Vec::new();
    let mut correspondences = Vec::new();
    for slot in slots {
        let pointer = slot_pointer(collection, default_mode, slot.token, slot.mode);
        fidelity.push(FidelityEntry {
            target: CorrespondenceTarget::Token { id: slot.token },
            pointer: pointer.clone(),
            status: Fidelity::Lossless,
        });
        correspondences.push(CorrespondenceRecord {
            target: CorrespondenceTarget::Token { id: slot.token },
            pointer,
            span: slot.span,
        });
    }
    for (name, reason) in unsupported {
        fidelity.push(FidelityEntry {
            target: CorrespondenceTarget::Document { id: document.id },
            pointer: format!("/css/custom_properties/--{name}"),
            status: Fidelity::Unsupported {
                reason: reason.clone(),
            },
        });
    }
    correspondences.sort_by_key(|record| record.span.start);
    Ok(AdapterReport {
        schema_version: 1,
        source_format: SOURCE_FORMAT.to_owned(),
        canonical_hash: Some(
            nuif_codec::canonical_hash(document)
                .map_err(|error| AdapterError::Canonical(error.to_string()))?,
        ),
        fidelity,
        correspondences,
        unmapped_source_preserved: true,
    })
}

fn slot_value(document: &Document, token: EntityId, mode: EntityId) -> Option<&PropertyValue> {
    let collection = document.token_collection_of(token)?;
    if mode == collection.default_mode {
        document.tokens.get(&token).map(|token| &token.value)
    } else {
        collection.tokens.get(&token)?.mode_values.get(&mode)
    }
}

fn set_slot_value(document: &mut Document, token: EntityId, mode: EntityId, value: PropertyValue) {
    let Some(collection_id) = document
        .token_collection_of(token)
        .map(|collection| collection.id)
    else {
        return;
    };
    let collection = document
        .token_collections
        .get_mut(&collection_id)
        .expect("collection id was just found");
    if mode == collection.default_mode {
        if let Some(token) = document.tokens.get_mut(&token) {
            token.value = value;
        }
    } else if let Some(member) = collection.tokens.get_mut(&token) {
        member.mode_values.insert(mode, value);
    }
}

/// Writes changed token values back into the retained CSS as span-exact edits.
///
/// Only values at existing correspondences may change. Unchanged values keep
/// their original text, and every byte outside an edited value span is retained.
///
/// # Errors
///
/// Rejects a retained source that no longer imports to the retained document,
/// structural or unmapped edits, values without an exact CSS representation and
/// output that does not re-import to the edited document.
pub fn synchronize(
    retained: &RetentiveSource,
    edited: &Document,
    profile: &CssTokenProfile,
) -> Result<SynchronizedSource, AdapterError> {
    let reimported = import_source(&retained.source, profile)?;
    if reimported.document != retained.document {
        return Err(AdapterError::StaleSource);
    }
    let mut projected = retained.document.clone();
    let mut edits = Vec::new();
    for record in &retained.report.correspondences {
        let CorrespondenceTarget::Token { id: token } = record.target else {
            continue;
        };
        let mode = mode_from_pointer(&retained.document, token, &record.pointer);
        let before = slot_value(&retained.document, token, mode);
        let after = slot_value(edited, token, mode);
        let (Some(before), Some(after)) = (before, after) else {
            continue;
        };
        if before == after {
            continue;
        }
        let token_type = edited
            .token_collection_of(token)
            .and_then(|collection| collection.tokens.get(&token))
            .map(|member| member.token_type);
        let replacement = token_type
            .and_then(|token_type| value::css_value_text(edited, token_type, after))
            .ok_or_else(|| AdapterError::UnrepresentableValue {
                pointer: record.pointer.clone(),
            })?;
        set_slot_value(&mut projected, token, mode, after.clone());
        edits.push(SourceEdit {
            target: record.target.clone(),
            pointer: record.pointer.clone(),
            span: record.span,
            replacement,
        });
    }
    if projected != *edited {
        let issues = count_differences(&projected, edited);
        let mut report = retained.report.clone();
        report.fidelity = vec![FidelityEntry {
            target: CorrespondenceTarget::Document { id: edited.id },
            pointer: "/".to_owned(),
            status: Fidelity::Unsupported {
                reason: format!("{issues} changes are outside mapped token value spans"),
            },
        }];
        return Err(AdapterError::UnmappedChanges {
            issues,
            report: Box::new(report),
        });
    }
    edits.sort_by_key(|edit| edit.span.start);
    let source = apply_scalar_edits(&retained.source, &edits)
        .map_err(|_| AdapterError::SynchronizationMismatch)?;
    let synchronized = import_source(&source, profile)?;
    if synchronized.document != *edited {
        return Err(AdapterError::SynchronizationMismatch);
    }
    Ok(SynchronizedSource {
        source,
        edits,
        report: synchronized.retentive.report,
    })
}

fn mode_from_pointer(document: &Document, token: EntityId, pointer: &str) -> EntityId {
    let collection = document
        .token_collection_of(token)
        .expect("correspondences only name collection tokens");
    pointer
        .rsplit_once("/mode_values/")
        .and_then(|(_, mode)| {
            collection
                .modes
                .iter()
                .find(|candidate| candidate.id.to_string() == mode)
        })
        .map_or(collection.default_mode, |mode| mode.id)
}

fn count_differences(left: &Document, right: &Document) -> usize {
    let tokens: BTreeSet<&EntityId> = left.tokens.keys().chain(right.tokens.keys()).collect();
    let token_differences = tokens
        .into_iter()
        .filter(|id| left.tokens.get(id) != right.tokens.get(id))
        .count();
    let collection_differences = usize::from(left.token_collections != right.token_collections);
    let other = usize::from(
        left.entities != right.entities
            || left.roots != right.roots
            || left.token_mode_selections != right.token_mode_selections
            || left.extensions != right.extensions,
    );
    (token_differences + collection_differences + other).max(1)
}

#[cfg(test)]
mod tests;
