#![doc = "`FigCraft` variables host profile (`nuif-figcraft-variables-0`) over RFC 0015 token collections."]
//!
//! The snapshot is the result object of `FigCraft`'s `variable.list` command.
//! Write plans are `figcraft-cli run` / MCP `batch` step lists. `FigCraft` stores
//! colour components and numbers as `f32`; this profile maps each stored value
//! to one canonical real (an exact `byte / 255` when the value is the `f32` of
//! one, otherwise the shortest decimal that round-trips the `f32`), so values
//! are exact in both directions.

use nuif_adapter::{
    CorrespondenceTarget, FidelityEntry, HostAdapterReport, HostCorrespondenceRecord, HostDirection,
};
use nuif_core::{
    CollectionToken, Document, EntityId, Fidelity, PropertyValue, Severity, Token, TokenCollection,
    TokenMode, TokenType, srgb_color_components, srgb_color_value, validate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

pub const PROFILE_NAME: &str = "nuif-figcraft-variables-0";
pub const HOST_APPLICATION: &str = "FigCraft";
pub const TESTED_HOST_VERSION: &str = "figcraft-cli 0.18.1";
pub const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_COLLECTIONS: usize = 256;
pub const MAX_MODES: usize = 64;
pub const MAX_VARIABLES: usize = 4_096;

/// `FigCraft` number-variable scopes that make a number a NUIF `dimension`.
pub const DIMENSION_SCOPES: &[&str] = &[
    "CORNER_RADIUS",
    "WIDTH_HEIGHT",
    "GAP",
    "STROKE_FLOAT",
    "EFFECT_FLOAT",
    "FONT_SIZE",
    "LINE_HEIGHT",
    "LETTER_SPACING",
    "PARAGRAPH_SPACING",
    "PARAGRAPH_INDENT",
];

/// Scopes written when a plan creates a `dimension` variable.
pub const CREATED_DIMENSION_SCOPES: &[&str] = &["CORNER_RADIUS", "WIDTH_HEIGHT", "GAP"];

const PLAN_COLLECTION_PREFIX: &str = "nuif-plan:collection:";
const PLAN_MODE_PREFIX: &str = "nuif-plan:mode:";
const PLAN_VARIABLE_PREFIX: &str = "nuif-plan:variable:";

#[derive(Clone, Debug, Error)]
pub enum AdapterError {
    #[error("snapshot exceeds the {MAX_SNAPSHOT_BYTES}-byte profile limit")]
    SnapshotTooLarge,
    #[error("snapshot JSON is invalid: {0}")]
    SnapshotSyntax(String),
    #[error("snapshot is outside the profile: {0}")]
    InvalidSnapshot(String),
    #[error("imported document is invalid: {0}")]
    InvalidDocument(String),
    #[error("document is outside the profile: {0}")]
    UnsupportedDocument(String),
    #[error("host state cannot be changed by this profile: {0}")]
    UnsupportedHostChange(String),
    #[error("value for {pointer} has no exact FigCraft representation")]
    UnrepresentableValue { pointer: String },
    #[error("the plan does not re-import to the document")]
    PlanMismatch,
    #[error("plan results do not match the plan: {0}")]
    ResultMismatch(String),
    #[error("canonical hashing failed: {0}")]
    Canonical(String),
}

/// The result object of `FigCraft` `variable.list`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct VariablesSnapshot {
    pub collections: Vec<HostCollection>,
    pub variables: Vec<HostVariable>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostCollection {
    pub id: String,
    pub name: String,
    /// Ordered; index 0 is the default mode.
    pub modes: Vec<HostMode>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostMode {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HostVariable {
    pub id: String,
    pub name: String,
    pub collection: String,
    #[serde(rename = "resolvedType")]
    pub resolved_type: String,
    pub values: BTreeMap<String, Value>,
    #[serde(
        default,
        rename = "codeSyntax",
        skip_serializing_if = "BTreeMap::is_empty"
    )]
    pub code_syntax: BTreeMap<String, String>,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scopes: Option<Vec<String>>,
}

/// Persistent mapping from `FigCraft` object ids to NUIF ids.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct VariablesCorrespondence {
    pub document: Option<EntityId>,
    pub collections: BTreeMap<String, EntityId>,
    pub modes: BTreeMap<String, EntityId>,
    pub variables: BTreeMap<String, EntityId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedVariables {
    pub document: Document,
    pub correspondence: VariablesCorrespondence,
    pub report: HostAdapterReport,
}

/// One `figcraft-cli run` / MCP `batch` step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandStep {
    pub command: String,
    pub params: Value,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VariablesPlan {
    pub steps: Vec<CommandStep>,
    /// Correspondence after the plan, with placeholder ids for created objects.
    pub planned_correspondence: VariablesCorrespondence,
    /// Step index and placeholder id of every object a step creates.
    pub created: Vec<(usize, String)>,
    /// Ordered mode placeholder ids of every created collection.
    pub created_modes: BTreeMap<String, Vec<String>>,
    pub report: HostAdapterReport,
}

/// Derives a stable NUIF id for a host object without a recorded correspondence.
#[must_use]
pub fn derived_id(kind: &str, host_id: &str) -> EntityId {
    let mut hasher = Sha256::new();
    hasher.update(PROFILE_NAME.as_bytes());
    hasher.update([0]);
    hasher.update(kind.as_bytes());
    hasher.update([0]);
    hasher.update(host_id.as_bytes());
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    EntityId::new(u128::from_be_bytes(bytes).max(1))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "host numbers are f32 values printed as f64; the cast is exact for them"
)]
fn host_f32(value: f64) -> f32 {
    value as f32
}

/// Canonical real for a stored `f32` number.
#[must_use]
pub fn canonical_number(value: f32) -> f64 {
    format!("{value}")
        .parse::<f64>()
        .unwrap_or_else(|_| f64::from(value))
}

/// Canonical real for a stored `f32` colour component.
#[must_use]
pub fn canonical_component(value: f32) -> f64 {
    let scaled = (f64::from(value) * 255.0).round();
    if (0.0..=255.0).contains(&scaled) && host_f32(scaled / 255.0).to_bits() == value.to_bits() {
        scaled / 255.0
    } else {
        canonical_number(value)
    }
}

fn representable_number(value: f64) -> bool {
    value.is_finite() && canonical_number(host_f32(value)).to_bits() == value.to_bits()
}

fn representable_component(value: f64) -> bool {
    value.is_finite() && canonical_component(host_f32(value)).to_bits() == value.to_bits()
}

/// Parses a bounded `variable.list` result object.
///
/// # Errors
///
/// Rejects input above [`MAX_SNAPSHOT_BYTES`] and malformed JSON.
pub fn parse_snapshot(bytes: &[u8]) -> Result<VariablesSnapshot, AdapterError> {
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(AdapterError::SnapshotTooLarge);
    }
    serde_json::from_slice(bytes).map_err(|error| AdapterError::SnapshotSyntax(error.to_string()))
}

#[derive(Clone, Debug, PartialEq)]
enum HostValue {
    Literal(PropertyValue),
    Alias(String),
}

fn token_type(variable: &HostVariable) -> Option<TokenType> {
    match variable.resolved_type.as_str() {
        "color" => Some(TokenType::Color),
        "number" => {
            let dimensional = variable.scopes.as_ref().is_some_and(|scopes| {
                !scopes.is_empty()
                    && scopes
                        .iter()
                        .all(|scope| DIMENSION_SCOPES.contains(&scope.as_str()))
            });
            Some(if dimensional {
                TokenType::Dimension
            } else {
                TokenType::Number
            })
        }
        "string" => Some(TokenType::String),
        "boolean" => Some(TokenType::Boolean),
        _ => None,
    }
}

fn host_value(value: &Value) -> Result<HostValue, String> {
    let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
    let inner = value.get("value").unwrap_or(&Value::Null);
    let real = |field: &Value| field.as_f64().filter(|number| number.is_finite());
    match kind {
        "color" => {
            let component = |name: &str| {
                inner
                    .get(name)
                    .and_then(real)
                    .map(|number| canonical_component(host_f32(number)))
                    .filter(|number| (0.0..=1.0).contains(number))
            };
            match (
                component("r"),
                component("g"),
                component("b"),
                component("a"),
            ) {
                (Some(r), Some(g), Some(b), Some(a)) => {
                    Ok(HostValue::Literal(srgb_color_value(r, g, b, a)))
                }
                _ => Err("colour value is malformed".to_owned()),
            }
        }
        "number" => real(inner)
            .map(|number| {
                HostValue::Literal(PropertyValue::Real(canonical_number(host_f32(number))))
            })
            .ok_or_else(|| "number value is malformed".to_owned()),
        "string" => inner
            .as_str()
            .map(|text| HostValue::Literal(PropertyValue::String(text.to_owned())))
            .ok_or_else(|| "string value is malformed".to_owned()),
        "boolean" => inner
            .as_bool()
            .map(|flag| HostValue::Literal(PropertyValue::Boolean(flag)))
            .ok_or_else(|| "boolean value is malformed".to_owned()),
        "alias" => inner
            .as_str()
            .map(|id| HostValue::Alias(id.to_owned()))
            .ok_or_else(|| "alias value is malformed".to_owned()),
        other => Err(format!(
            "value type `{other}` has no neutral representation"
        )),
    }
}

fn check_limits(snapshot: &VariablesSnapshot) -> Result<(), AdapterError> {
    if snapshot.collections.len() > MAX_COLLECTIONS {
        return Err(AdapterError::InvalidSnapshot(format!(
            "more than {MAX_COLLECTIONS} collections"
        )));
    }
    if snapshot.variables.len() > MAX_VARIABLES {
        return Err(AdapterError::InvalidSnapshot(format!(
            "more than {MAX_VARIABLES} variables"
        )));
    }
    let mut ids = BTreeSet::new();
    for collection in &snapshot.collections {
        if collection.modes.is_empty() || collection.modes.len() > MAX_MODES {
            return Err(AdapterError::InvalidSnapshot(format!(
                "collection {} has {} modes",
                collection.id,
                collection.modes.len()
            )));
        }
        if !ids.insert(collection.id.as_str())
            || collection
                .modes
                .iter()
                .any(|mode| !ids.insert(mode.id.as_str()))
        {
            return Err(AdapterError::InvalidSnapshot(format!(
                "duplicate host id in collection {}",
                collection.id
            )));
        }
    }
    for variable in &snapshot.variables {
        if !ids.insert(variable.id.as_str()) {
            return Err(AdapterError::InvalidSnapshot(format!(
                "duplicate host id {}",
                variable.id
            )));
        }
    }
    Ok(())
}

/// Imports a `variable.list` snapshot as RFC 0015 token collections.
///
/// Variables whose type or values have no neutral representation (for example
/// `colorAlpha` and `colorMix` calculations), and variables aliasing them, are
/// not imported; each receives an `unsupported` fidelity entry and remains
/// untouched in the host. A non-default mode value equal to the default-mode
/// value is omitted, since RFC 0015 gives such a mode the default value.
///
/// # Errors
///
/// Rejects snapshots outside the bounded profile and documents that fail
/// validation.
#[expect(
    clippy::too_many_lines,
    reason = "the import stages stay together so each fidelity outcome is auditable"
)]
pub fn import_snapshot(
    snapshot: &VariablesSnapshot,
    correspondence: &VariablesCorrespondence,
) -> Result<ImportedVariables, AdapterError> {
    check_limits(snapshot)?;
    let mut mapping = correspondence.clone();
    let collections: BTreeMap<&str, &HostCollection> = snapshot
        .collections
        .iter()
        .map(|collection| (collection.id.as_str(), collection))
        .collect();
    let document_id = *mapping.document.get_or_insert_with(|| {
        derived_id(
            "document",
            snapshot
                .collections
                .first()
                .map_or("figcraft", |collection| collection.id.as_str()),
        )
    });
    for collection in &snapshot.collections {
        mapping
            .collections
            .entry(collection.id.clone())
            .or_insert_with(|| derived_id("collection", &collection.id));
        for mode in &collection.modes {
            mapping
                .modes
                .entry(mode.id.clone())
                .or_insert_with(|| derived_id("mode", &mode.id));
        }
    }

    let mut unsupported: BTreeMap<String, String> = BTreeMap::new();
    let mut parsed: BTreeMap<&str, (TokenType, Vec<HostValue>)> = BTreeMap::new();
    for variable in &snapshot.variables {
        let Some(collection) = collections.get(variable.collection.as_str()) else {
            return Err(AdapterError::InvalidSnapshot(format!(
                "variable {} names missing collection {}",
                variable.id, variable.collection
            )));
        };
        let Some(token_type) = token_type(variable) else {
            unsupported.insert(
                variable.id.clone(),
                format!("type `{}` is outside the profile", variable.resolved_type),
            );
            continue;
        };
        let mut values = Vec::with_capacity(collection.modes.len());
        let mut problem = None;
        for mode in &collection.modes {
            match variable.values.get(&mode.id).map(host_value) {
                Some(Ok(value)) => values.push(value),
                Some(Err(reason)) => problem = Some(reason),
                None => problem = Some(format!("no value for mode {}", mode.id)),
            }
        }
        if let Some(reason) = problem {
            unsupported.insert(variable.id.clone(), reason);
            continue;
        }
        let literal_mismatch = values.iter().any(|value| {
            matches!(value, HostValue::Literal(literal) if !nuif_core::literal_matches_type(token_type, literal))
        });
        if literal_mismatch {
            unsupported.insert(
                variable.id.clone(),
                "value does not match the variable type".to_owned(),
            );
            continue;
        }
        parsed.insert(variable.id.as_str(), (token_type, values));
    }
    loop {
        let mut changed = false;
        let ids: Vec<&str> = parsed.keys().copied().collect();
        for id in ids {
            let (token_type, values) = &parsed[id];
            let reason = values.iter().find_map(|value| match value {
                HostValue::Alias(target) => match parsed.get(target.as_str()) {
                    None => Some(format!("alias target {target} is not imported")),
                    Some((target_type, _)) if target_type != token_type => {
                        Some(format!("alias target {target} has a different type"))
                    }
                    Some(_) => None,
                },
                HostValue::Literal(_) => None,
            });
            if let Some(reason) = reason {
                unsupported.insert(id.to_owned(), reason);
                parsed.remove(id);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let mut document = Document::empty(document_id);
    let mut fidelity = Vec::new();
    let mut correspondences = Vec::new();
    for collection in &snapshot.collections {
        let collection_id = mapping.collections[&collection.id];
        let mode_ids: Vec<EntityId> = collection
            .modes
            .iter()
            .map(|mode| mapping.modes[&mode.id])
            .collect();
        let mut members = BTreeMap::new();
        for variable in snapshot
            .variables
            .iter()
            .filter(|variable| variable.collection == collection.id)
        {
            let Some((token_type, values)) = parsed.get(variable.id.as_str()) else {
                continue;
            };
            let token_id = *mapping
                .variables
                .entry(variable.id.clone())
                .or_insert_with(|| derived_id("variable", &variable.id));
            let mut neutral: Vec<PropertyValue> = Vec::with_capacity(values.len());
            for value in values {
                neutral.push(match value {
                    HostValue::Literal(literal) => literal.clone(),
                    HostValue::Alias(target) => PropertyValue::Token(
                        *mapping
                            .variables
                            .entry(target.clone())
                            .or_insert_with(|| derived_id("variable", target)),
                    ),
                });
            }
            let mode_values: BTreeMap<EntityId, PropertyValue> = neutral
                .iter()
                .enumerate()
                .skip(1)
                .filter(|(_, value)| **value != neutral[0])
                .map(|(index, value)| (mode_ids[index], value.clone()))
                .collect();
            document.tokens.insert(
                token_id,
                Token {
                    id: token_id,
                    name: variable.name.clone(),
                    value: neutral[0].clone(),
                },
            );
            members.insert(
                token_id,
                CollectionToken {
                    token_type: *token_type,
                    mode_values,
                },
            );
            correspondences.push(HostCorrespondenceRecord {
                target: CorrespondenceTarget::Token { id: token_id },
                host_object_id: variable.id.clone(),
                host_property: None,
            });
            for mode in &collection.modes {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Token { id: token_id },
                    pointer: format!("/host/variables/{}/values/{}", variable.id, mode.id),
                    status: Fidelity::Lossless,
                });
            }
            if !variable.description.is_empty() {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Token { id: token_id },
                    pointer: format!("/host/variables/{}/description", variable.id),
                    status: Fidelity::Unsupported {
                        reason: "token descriptions are outside RFC 0015".to_owned(),
                    },
                });
            }
        }
        correspondences.push(HostCorrespondenceRecord {
            target: CorrespondenceTarget::Document { id: document_id },
            host_object_id: collection.id.clone(),
            host_property: Some("variable_collection".to_owned()),
        });
        document.token_collections.insert(
            collection_id,
            TokenCollection {
                id: collection_id,
                name: collection.name.clone(),
                modes: collection
                    .modes
                    .iter()
                    .zip(&mode_ids)
                    .map(|(mode, id)| TokenMode {
                        id: *id,
                        name: mode.name.clone(),
                    })
                    .collect(),
                default_mode: mode_ids[0],
                tokens: members,
            },
        );
    }
    for (id, reason) in unsupported {
        fidelity.push(FidelityEntry {
            target: CorrespondenceTarget::Document { id: document_id },
            pointer: format!("/host/variables/{id}"),
            status: Fidelity::Unsupported { reason },
        });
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
    let report = host_report(&document, HostDirection::Import, fidelity, correspondences)?;
    Ok(ImportedVariables {
        document,
        correspondence: mapping,
        report,
    })
}

fn host_report(
    document: &Document,
    direction: HostDirection,
    fidelity: Vec<FidelityEntry>,
    mut correspondences: Vec<HostCorrespondenceRecord>,
) -> Result<HostAdapterReport, AdapterError> {
    correspondences.sort();
    Ok(HostAdapterReport {
        schema_version: 1,
        profile: PROFILE_NAME.to_owned(),
        direction,
        host_application: HOST_APPLICATION.to_owned(),
        host_api_version: TESTED_HOST_VERSION.to_owned(),
        host_document_revision: None,
        canonical_hash: Some(
            nuif_codec::canonical_hash(document)
                .map_err(|error| AdapterError::Canonical(error.to_string()))?,
        ),
        fidelity,
        correspondences,
        unmapped_host_data_preserved: true,
    })
}

fn host_type_name(token_type: TokenType) -> &'static str {
    match token_type {
        TokenType::Color => "color",
        TokenType::Dimension | TokenType::Number => "number",
        TokenType::String => "string",
        TokenType::Boolean => "boolean",
    }
}

/// The effective value of `token` in each collection mode, in mode order.
fn mode_values(collection: &TokenCollection, token: &Token) -> Vec<PropertyValue> {
    let member = &collection.tokens[&token.id];
    collection
        .modes
        .iter()
        .map(|mode| {
            member
                .mode_values
                .get(&mode.id)
                .unwrap_or(&token.value)
                .clone()
        })
        .collect()
}

struct PlanContext {
    /// NUIF token id → host variable id or `$ref` name.
    variable_refs: BTreeMap<EntityId, Value>,
}

impl PlanContext {
    fn host_value(&self, value: &PropertyValue, pointer: &str) -> Result<Value, AdapterError> {
        let unrepresentable = || AdapterError::UnrepresentableValue {
            pointer: pointer.to_owned(),
        };
        match value {
            PropertyValue::Token(target) => self
                .variable_refs
                .get(target)
                .map(|reference| json!({ "alias": reference }))
                .ok_or_else(|| {
                    AdapterError::UnsupportedDocument(format!(
                        "alias target {target} at {pointer} is not in a planned collection"
                    ))
                }),
            PropertyValue::Real(number) if representable_number(*number) => Ok(json!(number)),
            PropertyValue::String(text) => Ok(json!(text)),
            PropertyValue::Boolean(flag) => Ok(json!(flag)),
            PropertyValue::Object(_) => {
                let [r, g, b, a] = srgb_color_components(value).ok_or_else(unrepresentable)?;
                if [r, g, b, a].into_iter().all(representable_component) {
                    Ok(json!({ "r": r, "g": g, "b": b, "a": a }))
                } else {
                    Err(unrepresentable())
                }
            }
            _ => Err(unrepresentable()),
        }
    }
}

fn alias_order(
    collection: &TokenCollection,
    document: &Document,
    new_tokens: &BTreeSet<EntityId>,
) -> Vec<EntityId> {
    let mut ordered = Vec::new();
    let mut placed: BTreeSet<EntityId> = BTreeSet::new();
    let mut pending: Vec<EntityId> = collection.tokens.keys().copied().collect();
    while !pending.is_empty() {
        let before = pending.len();
        pending.retain(|id| {
            let token = &document.tokens[id];
            let ready = mode_values(collection, token)
                .iter()
                .all(|value| match value {
                    PropertyValue::Token(target) => {
                        !new_tokens.contains(target) || placed.contains(target)
                    }
                    _ => true,
                });
            if ready {
                ordered.push(*id);
                placed.insert(*id);
            }
            !ready
        });
        if pending.len() == before {
            // Cross-collection aliases to tokens planned later; keep stable order.
            ordered.append(&mut pending);
        }
    }
    ordered
}

/// Plans `figcraft-cli run` steps that make the host variables equal `document`.
///
/// Existing host variables are updated per mode with `variable.set`; missing
/// collections and variables are created. The plan is applied to a simulated
/// copy of the snapshot and re-imported; it is returned only when that
/// re-import equals `document`.
///
/// # Errors
///
/// Rejects documents with entity content or flat tokens, structural changes to
/// existing host collections (rename, mode changes, deletion), type changes,
/// values without an exact `f32` representation and any plan that does not
/// re-import to `document`.
#[expect(
    clippy::too_many_lines,
    reason = "plan stages stay together so each refusal is auditable"
)]
pub fn plan_variables(
    document: &Document,
    snapshot: &VariablesSnapshot,
    correspondence: &VariablesCorrespondence,
) -> Result<VariablesPlan, AdapterError> {
    check_limits(snapshot)?;
    if !document.entities.is_empty() || !document.token_mode_selections.is_empty() {
        return Err(AdapterError::UnsupportedDocument(
            "only token collections are in this profile".to_owned(),
        ));
    }
    if document
        .tokens
        .keys()
        .any(|token| document.token_collection_of(*token).is_none())
    {
        return Err(AdapterError::UnsupportedDocument(
            "flat tokens outside collections are outside this profile".to_owned(),
        ));
    }
    let current = import_snapshot(snapshot, correspondence)?;
    let mapping = current.correspondence.clone();
    let host_collection_of: BTreeMap<EntityId, &HostCollection> = snapshot
        .collections
        .iter()
        .map(|collection| (mapping.collections[&collection.id], collection))
        .collect();
    let host_variable_of: BTreeMap<EntityId, &HostVariable> = snapshot
        .variables
        .iter()
        .filter_map(|variable| {
            mapping
                .variables
                .get(&variable.id)
                .filter(|id| current.document.tokens.contains_key(id))
                .map(|id| (*id, variable))
        })
        .collect();
    for (nuif_id, host) in &host_collection_of {
        if !document.token_collections.contains_key(nuif_id) {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "deleting collection {} is outside this profile",
                host.id
            )));
        }
    }
    for (nuif_id, host) in &host_variable_of {
        if !document.tokens.contains_key(nuif_id) {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "deleting variable {} is outside this profile",
                host.id
            )));
        }
    }

    let mut planned = mapping.clone();
    planned.document = Some(document.id);
    let mut context = PlanContext {
        variable_refs: host_variable_of
            .iter()
            .map(|(id, variable)| (*id, json!(variable.id)))
            .collect(),
    };
    let new_tokens: BTreeSet<EntityId> = document
        .tokens
        .keys()
        .filter(|id| !host_variable_of.contains_key(id))
        .copied()
        .collect();
    let mut steps = Vec::new();
    let mut created = Vec::new();
    let mut created_modes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut fidelity = Vec::new();
    let mut correspondences = Vec::new();
    let mut counter = 0_usize;
    // Reserve `$ref` names for every new token first so cross-collection aliases resolve.
    let mut new_names: BTreeMap<EntityId, String> = BTreeMap::new();
    for id in &new_tokens {
        let name = format!("v{}", new_names.len());
        context.variable_refs.insert(*id, json!({ "$ref": name }));
        new_names.insert(*id, name);
    }

    for (collection_id, collection) in &document.token_collections {
        let mode_names: Vec<&str> = collection
            .modes
            .iter()
            .map(|mode| mode.name.as_str())
            .collect();
        let collection_ref = if let Some(host) = host_collection_of.get(collection_id) {
            let host_modes: Vec<&str> = host.modes.iter().map(|mode| mode.name.as_str()).collect();
            if host.name != collection.name || host_modes != mode_names {
                return Err(AdapterError::UnsupportedHostChange(format!(
                    "collection {} differs in name or modes; structural collection edits are outside this profile",
                    host.id
                )));
            }
            json!(host.id)
        } else {
            let name = format!("c{counter}");
            counter += 1;
            let placeholder = format!("{PLAN_COLLECTION_PREFIX}{collection_id}");
            created.push((steps.len(), placeholder.clone()));
            steps.push(CommandStep {
                command: "variable.createCollection".to_owned(),
                params: json!({ "name": collection.name, "modes": mode_names }),
                name: Some(name.clone()),
            });
            let mut mode_placeholders = Vec::with_capacity(collection.modes.len());
            for mode in &collection.modes {
                let mode_placeholder = format!("{PLAN_MODE_PREFIX}{}", mode.id);
                planned.modes.insert(mode_placeholder.clone(), mode.id);
                mode_placeholders.push(mode_placeholder);
            }
            created_modes.insert(placeholder.clone(), mode_placeholders);
            planned.collections.insert(placeholder, *collection_id);
            json!({ "$ref": name })
        };

        for token_id in alias_order(collection, document, &new_tokens) {
            let token = &document.tokens[&token_id];
            let member = &collection.tokens[&token_id];
            let values = mode_values(collection, token);
            let pointer = format!("/tokens/{token_id}");
            if let Some(host) = host_variable_of.get(&token_id) {
                let (host_type, host_values) = current
                    .document
                    .token_collection_of(token_id)
                    .map(|current_collection| {
                        let current_token = &current.document.tokens[&token_id];
                        (
                            current_collection.tokens[&token_id].token_type,
                            mode_values(current_collection, current_token),
                        )
                    })
                    .ok_or(AdapterError::PlanMismatch)?;
                if host_type != member.token_type {
                    return Err(AdapterError::UnsupportedHostChange(format!(
                        "variable {} changes type",
                        host.id
                    )));
                }
                if host.name != token.name {
                    steps.push(CommandStep {
                        command: "variable.update".to_owned(),
                        params: json!({ "variable": host.id, "name": token.name }),
                        name: None,
                    });
                }
                for ((mode, value), current_value) in
                    collection.modes.iter().zip(&values).zip(&host_values)
                {
                    if value != current_value {
                        steps.push(CommandStep {
                            command: "variable.set".to_owned(),
                            params: json!({
                                "variable": host.id,
                                "mode": mode.name,
                                "value": context.host_value(value, &pointer)?,
                            }),
                            name: None,
                        });
                    }
                }
                correspondences.push(HostCorrespondenceRecord {
                    target: CorrespondenceTarget::Token { id: token_id },
                    host_object_id: host.id.clone(),
                    host_property: None,
                });
            } else {
                let name = new_names[&token_id].clone();
                let placeholder = format!("{PLAN_VARIABLE_PREFIX}{token_id}");
                let mut host_values = serde_json::Map::new();
                for (mode, value) in collection.modes.iter().zip(&values) {
                    host_values.insert(mode.name.clone(), context.host_value(value, &pointer)?);
                }
                created.push((steps.len(), placeholder.clone()));
                steps.push(CommandStep {
                    command: "variable.create".to_owned(),
                    params: json!({
                        "collection": collection_ref,
                        "name": token.name,
                        "type": host_type_name(member.token_type),
                        "values": host_values,
                    }),
                    name: Some(name.clone()),
                });
                let mut update = json!({
                    "variable": { "$ref": name },
                    "codeSyntax": { "WEB": format!("var(--{})", token.name) },
                });
                if member.token_type == TokenType::Dimension {
                    update["scopes"] = json!(CREATED_DIMENSION_SCOPES);
                }
                steps.push(CommandStep {
                    command: "variable.update".to_owned(),
                    params: update,
                    name: None,
                });
                planned.variables.insert(placeholder.clone(), token_id);
                correspondences.push(HostCorrespondenceRecord {
                    target: CorrespondenceTarget::Token { id: token_id },
                    host_object_id: placeholder,
                    host_property: None,
                });
            }
            for mode in &collection.modes {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Token { id: token_id },
                    pointer: format!("{pointer}/modes/{}", mode.id),
                    status: Fidelity::Lossless,
                });
            }
        }
    }

    let simulated = simulate(snapshot, &steps, &created, &created_modes)?;
    let reimported = import_snapshot(&simulated, &planned)?;
    if reimported.document != *document {
        return Err(AdapterError::PlanMismatch);
    }
    let report = host_report(document, HostDirection::Export, fidelity, correspondences)?;
    Ok(VariablesPlan {
        steps,
        planned_correspondence: planned,
        created,
        created_modes,
        report,
    })
}

fn resolve_reference(value: &Value, names: &BTreeMap<String, String>) -> Option<String> {
    match value {
        Value::String(id) => Some(id.clone()),
        Value::Object(object) => object
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|name| names.get(name).cloned()),
        _ => None,
    }
}

fn simulated_value(value: &Value, names: &BTreeMap<String, String>) -> Option<Value> {
    if let Some(reference) = value.get("alias") {
        return resolve_reference(reference, names)
            .map(|id| json!({ "type": "alias", "value": id }));
    }
    match value {
        Value::Number(number) => {
            let number = number.as_f64()?;
            Some(json!({ "type": "number", "value": f64::from(host_f32(number)) }))
        }
        Value::String(text) => Some(json!({ "type": "string", "value": text })),
        Value::Bool(flag) => Some(json!({ "type": "boolean", "value": flag })),
        Value::Object(object) => {
            let component = |name: &str| {
                object
                    .get(name)
                    .and_then(Value::as_f64)
                    .map(|v| f64::from(host_f32(v)))
            };
            Some(json!({ "type": "color", "value": {
                "r": component("r")?, "g": component("g")?, "b": component("b")?, "a": component("a")?,
            }}))
        }
        _ => None,
    }
}

/// Applies plan steps to a snapshot copy with `FigCraft`'s documented semantics
/// for the commands this profile emits. Created objects take placeholder ids.
#[expect(
    clippy::too_many_lines,
    reason = "one match arm per emitted host command keeps the simulated semantics auditable"
)]
fn simulate(
    snapshot: &VariablesSnapshot,
    steps: &[CommandStep],
    created: &[(usize, String)],
    created_modes: &BTreeMap<String, Vec<String>>,
) -> Result<VariablesSnapshot, AdapterError> {
    let mut state = snapshot.clone();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let placeholders: BTreeMap<usize, &str> = created
        .iter()
        .map(|(step, id)| (*step, id.as_str()))
        .collect();
    let fail =
        |step: usize| AdapterError::ResultMismatch(format!("simulation failed at step {step}"));
    for (index, step) in steps.iter().enumerate() {
        let params = &step.params;
        match step.command.as_str() {
            "variable.createCollection" => {
                let id = placeholders
                    .get(&index)
                    .ok_or_else(|| fail(index))?
                    .to_string();
                let mode_ids = created_modes.get(&id).ok_or_else(|| fail(index))?;
                let mode_names = params["modes"].as_array().ok_or_else(|| fail(index))?;
                if mode_names.len() != mode_ids.len() {
                    return Err(fail(index));
                }
                let modes = mode_names
                    .iter()
                    .zip(mode_ids)
                    .map(|(name, mode_id)| HostMode {
                        id: mode_id.clone(),
                        name: name.as_str().unwrap_or_default().to_owned(),
                    })
                    .collect();
                state.collections.push(HostCollection {
                    id: id.clone(),
                    name: params["name"].as_str().unwrap_or_default().to_owned(),
                    modes,
                });
                if let Some(name) = &step.name {
                    names.insert(name.clone(), id);
                }
            }
            "variable.create" => {
                let id = placeholders
                    .get(&index)
                    .ok_or_else(|| fail(index))?
                    .to_string();
                let collection_id =
                    resolve_reference(&params["collection"], &names).ok_or_else(|| fail(index))?;
                let collection = state
                    .collections
                    .iter()
                    .find(|collection| collection.id == collection_id)
                    .ok_or_else(|| fail(index))?;
                let mut values = BTreeMap::new();
                for mode in &collection.modes {
                    let value = params["values"]
                        .get(&mode.name)
                        .ok_or_else(|| fail(index))?;
                    values.insert(
                        mode.id.clone(),
                        simulated_value(value, &names).ok_or_else(|| fail(index))?,
                    );
                }
                state.variables.push(HostVariable {
                    id: id.clone(),
                    name: params["name"].as_str().unwrap_or_default().to_owned(),
                    collection: collection_id,
                    resolved_type: params["type"].as_str().unwrap_or_default().to_owned(),
                    values,
                    code_syntax: BTreeMap::new(),
                    description: String::new(),
                    scopes: None,
                });
                if let Some(name) = &step.name {
                    names.insert(name.clone(), id);
                }
            }
            "variable.set" | "variable.update" => {
                let id =
                    resolve_reference(&params["variable"], &names).ok_or_else(|| fail(index))?;
                let collections = state.collections.clone();
                let variable = state
                    .variables
                    .iter_mut()
                    .find(|variable| variable.id == id)
                    .ok_or_else(|| fail(index))?;
                if step.command == "variable.set" {
                    let mode_name = params["mode"].as_str().ok_or_else(|| fail(index))?;
                    let mode = collections
                        .iter()
                        .find(|collection| collection.id == variable.collection)
                        .and_then(|collection| {
                            collection.modes.iter().find(|mode| mode.name == mode_name)
                        })
                        .ok_or_else(|| fail(index))?;
                    let value =
                        simulated_value(&params["value"], &names).ok_or_else(|| fail(index))?;
                    variable.values.insert(mode.id.clone(), value);
                } else {
                    if let Some(name) = params.get("name").and_then(Value::as_str) {
                        name.clone_into(&mut variable.name);
                    }
                    if let Some(scopes) = params.get("scopes").and_then(Value::as_array) {
                        variable.scopes = Some(
                            scopes
                                .iter()
                                .filter_map(|scope| scope.as_str().map(str::to_owned))
                                .collect(),
                        );
                    }
                    if let Some(web) = params.pointer("/codeSyntax/WEB").and_then(Value::as_str) {
                        variable
                            .code_syntax
                            .insert("WEB".to_owned(), web.to_owned());
                    }
                }
            }
            _ => return Err(fail(index)),
        }
    }
    Ok(state)
}

/// Applies a plan to a snapshot copy, as a dry run of the host commands.
/// Created objects take the plan's placeholder ids.
///
/// # Errors
///
/// Rejects steps outside the commands this profile emits.
pub fn simulate_plan(
    snapshot: &VariablesSnapshot,
    plan: &VariablesPlan,
) -> Result<VariablesSnapshot, AdapterError> {
    simulate(snapshot, &plan.steps, &plan.created, &plan.created_modes)
}

/// Replaces placeholder ids in `plan.planned_correspondence` with the host ids
/// returned by the applied steps and the post-apply snapshot.
///
/// `results` holds, per step, the `result.id` of the corresponding
/// `figcraft-cli run` output line, if any.
///
/// # Errors
///
/// Rejects a result list that does not match the plan, or a post-apply
/// snapshot without the created collection modes.
pub fn bind_results(
    plan: &VariablesPlan,
    results: &[Option<String>],
    after: &VariablesSnapshot,
) -> Result<VariablesCorrespondence, AdapterError> {
    if results.len() != plan.steps.len() {
        return Err(AdapterError::ResultMismatch(format!(
            "{} results for {} steps",
            results.len(),
            plan.steps.len()
        )));
    }
    let mut bound = plan.planned_correspondence.clone();
    for (step, placeholder) in &plan.created {
        let host_id = results[*step]
            .clone()
            .ok_or_else(|| AdapterError::ResultMismatch(format!("step {step} returned no id")))?;
        if let Some(entity) = bound.collections.remove(placeholder) {
            let collection = after
                .collections
                .iter()
                .find(|collection| collection.id == host_id)
                .ok_or_else(|| {
                    AdapterError::ResultMismatch(format!("collection {host_id} is missing"))
                })?;
            let mode_placeholders = plan.created_modes.get(placeholder).ok_or_else(|| {
                AdapterError::ResultMismatch(format!("no modes recorded for {placeholder}"))
            })?;
            if mode_placeholders.len() != collection.modes.len() {
                return Err(AdapterError::ResultMismatch(format!(
                    "collection {host_id} has {} modes; the plan created {}",
                    collection.modes.len(),
                    mode_placeholders.len()
                )));
            }
            for (host_mode, mode_placeholder) in collection.modes.iter().zip(mode_placeholders) {
                let mode = bound.modes.remove(mode_placeholder).ok_or_else(|| {
                    AdapterError::ResultMismatch(format!("mode {mode_placeholder} is not planned"))
                })?;
                bound.modes.insert(host_mode.id.clone(), mode);
            }
            bound.collections.insert(host_id, entity);
        } else if let Some(entity) = bound.variables.remove(placeholder) {
            bound.variables.insert(host_id, entity);
        } else {
            return Err(AdapterError::ResultMismatch(format!(
                "placeholder {placeholder} is not planned"
            )));
        }
    }
    Ok(bound)
}

#[cfg(test)]
mod tests;
