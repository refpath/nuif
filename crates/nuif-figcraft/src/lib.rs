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
    TokenMode, TokenType, srgb_color_value, validate,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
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

mod nodes;
mod plan;
mod saved;

pub use nodes::{
    BINDINGS_NAMESPACE, ImportedNodes, MAX_NODE_SNAPSHOT_BYTES, MAX_NODES, NODES_PROFILE_NAME,
    NUIF_ID_KEY, NodeContext, NodeCorrespondence, NodePlan, NodeSnapshot, OPAQUE_NAMESPACE,
    STYLES_NAMESPACE, UNOBSERVED_TEXT_PROPERTIES, VariablesContext, bind_node_results,
    complete_snapshot, face_asset_id, import_nodes, import_nodes_in, import_nodes_with,
    parse_node_snapshot, plan_nodes, plan_nodes_in, plan_nodes_with, simulate_node_plan,
};
pub use saved::{
    MAX_SAVED_ARCHIVE_BYTES, MAX_SAVED_DOCUMENT_BYTES, SAVED_DOCUMENT_VERSION, SavedSupplement,
    parse_saved_document, read_saved_supplement,
};

pub use plan::{
    CommandStep, VariablesPlan, bind_results, is_library_id, plan_variables, plan_variables_with,
    simulate_plan,
};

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

/// Host-specific choices for import and planning.
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is an independent serialized option of the host profile"
)]
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct HostOptions {
    /// Name tokens after `codeSyntax.WEB = var(--name)` when present, and keep
    /// host variable names; plans then maintain `codeSyntax.WEB` instead of
    /// renaming variables.
    #[serde(default)]
    pub names_from_code_syntax: bool,
    /// Leave host collections and variables absent from the document untouched.
    #[serde(default)]
    pub retain_unmanaged: bool,
    /// Delete host collections, modes and variables absent from the document.
    #[serde(default)]
    pub allow_deletions: bool,
    /// Compare and write resolved values: an existing host variable is set
    /// only where its resolved value differs, and then to the resolved
    /// literal, so the host's own alias structure is kept elsewhere.
    #[serde(default)]
    pub resolved_values: bool,
    /// Plan only tokens with a linked host variable; never create
    /// collections or variables.
    #[serde(default)]
    pub skip_unlinked: bool,
}

impl VariablesCorrespondence {
    /// Rewrites NUIF ids after another adapter assigned new ids (for example
    /// the ids returned by `nuif_css_tokens::synchronize_sources`).
    pub fn remap(&mut self, remapped: &BTreeMap<EntityId, EntityId>) {
        for map in [&mut self.collections, &mut self.modes, &mut self.variables] {
            for id in map.values_mut() {
                if let Some(new) = remapped.get(id) {
                    *id = *new;
                }
            }
        }
    }
}

/// Outcome of [`link_correspondence`].
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct LinkReport {
    pub linked_collections: usize,
    pub linked_variables: usize,
    /// Document token names without a host variable; plans create them.
    pub unmatched_tokens: Vec<String>,
    /// Host variable ids in linked collections without a document token.
    pub unmatched_host_variables: Vec<String>,
    /// Names with more than one host candidate; left unlinked.
    pub ambiguous: Vec<String>,
}

/// Links an existing host file to `document` without a stored correspondence.
///
/// Collections and modes are matched by name; variables in a linked
/// collection by `codeSyntax.WEB = var(--name)`, else by name. Only unique
/// matches are linked.
#[must_use]
pub fn link_correspondence(
    document: &Document,
    snapshot: &VariablesSnapshot,
) -> (VariablesCorrespondence, LinkReport) {
    let mut correspondence = VariablesCorrespondence {
        document: Some(document.id),
        ..VariablesCorrespondence::default()
    };
    let mut report = LinkReport::default();
    let mut linked_hosts = BTreeSet::new();
    for collection in document.token_collections.values() {
        let candidates: Vec<&HostCollection> = snapshot
            .collections
            .iter()
            .filter(|host| host.name == collection.name)
            .collect();
        let host = match candidates.as_slice() {
            [host] => *host,
            [] => {
                report.unmatched_tokens.extend(
                    collection
                        .tokens
                        .keys()
                        .filter_map(|id| document.tokens.get(id).map(|token| token.name.clone())),
                );
                continue;
            }
            _ => {
                report.ambiguous.push(collection.name.clone());
                continue;
            }
        };
        report.linked_collections += 1;
        linked_hosts.insert(host.id.as_str());
        correspondence
            .collections
            .insert(host.id.clone(), collection.id);
        for mode in &collection.modes {
            if let Some(host_mode) = host
                .modes
                .iter()
                .find(|candidate| candidate.name == mode.name)
            {
                correspondence.modes.insert(host_mode.id.clone(), mode.id);
            }
        }
        let variables: Vec<&HostVariable> = snapshot
            .variables
            .iter()
            .filter(|variable| variable.collection == host.id)
            .collect();
        let mut used = BTreeSet::new();
        for token_id in collection.tokens.keys() {
            let Some(token) = document.tokens.get(token_id) else {
                continue;
            };
            let web = format!("var(--{})", token.name);
            let by_code: Vec<&&HostVariable> = variables
                .iter()
                .filter(|variable| variable.code_syntax.get("WEB") == Some(&web))
                .collect();
            let by_name: Vec<&&HostVariable> = variables
                .iter()
                .filter(|variable| variable.name == token.name)
                .collect();
            let chosen = match (by_code.as_slice(), by_name.as_slice()) {
                ([variable], _) | ([], [variable]) => Some(**variable),
                ([], []) => {
                    report.unmatched_tokens.push(token.name.clone());
                    None
                }
                _ => {
                    report.ambiguous.push(token.name.clone());
                    None
                }
            };
            if let Some(variable) = chosen
                && used.insert(variable.id.as_str())
            {
                correspondence
                    .variables
                    .insert(variable.id.clone(), *token_id);
                report.linked_variables += 1;
            }
        }
        report.unmatched_host_variables.extend(
            variables
                .iter()
                .filter(|variable| !used.contains(variable.id.as_str()))
                .map(|variable| variable.id.clone()),
        );
    }
    let _ = linked_hosts;
    (correspondence, report)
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
pub fn import_snapshot(
    snapshot: &VariablesSnapshot,
    correspondence: &VariablesCorrespondence,
) -> Result<ImportedVariables, AdapterError> {
    import_snapshot_with(snapshot, correspondence, &HostOptions::default())
}

fn token_name(variable: &HostVariable, options: &HostOptions) -> String {
    if options.names_from_code_syntax
        && let Some(name) = variable
            .code_syntax
            .get("WEB")
            .and_then(|web| web.strip_prefix("var(--"))
            .and_then(|rest| rest.strip_suffix(')'))
            .filter(|name| !name.is_empty())
    {
        return name.to_owned();
    }
    variable.name.clone()
}

/// [`import_snapshot`] with explicit [`HostOptions`].
///
/// # Errors
///
/// As [`import_snapshot`].
#[expect(
    clippy::too_many_lines,
    reason = "the import stages stay together so each fidelity outcome is auditable"
)]
pub fn import_snapshot_with(
    snapshot: &VariablesSnapshot,
    correspondence: &VariablesCorrespondence,
    options: &HostOptions,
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
                    name: token_name(variable, options),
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

#[cfg(test)]
mod tests;
