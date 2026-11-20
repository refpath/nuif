//! Host write plans, their simulation and result binding.

use crate::{
    AdapterError, CREATED_DIMENSION_SCOPES, HostCollection, HostMode, HostOptions, HostVariable,
    PLAN_COLLECTION_PREFIX, PLAN_MODE_PREFIX, PLAN_VARIABLE_PREFIX, VariablesCorrespondence,
    VariablesSnapshot, check_limits, host_f32, host_report, import_snapshot_with,
    representable_component, representable_number,
};
use nuif_adapter::{
    CorrespondenceTarget, FidelityEntry, HostAdapterReport, HostCorrespondenceRecord, HostDirection,
};
use nuif_core::{
    Document, EntityId, Fidelity, PropertyValue, TokenCollection, TokenType, resolve_token_value,
    srgb_color_components,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// One `figcraft-cli run` / MCP `batch` step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CommandStep {
    pub command: String,
    pub params: Value,
    #[serde(rename = "as", default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

fn step(command: &str, params: Value, name: Option<String>) -> CommandStep {
    CommandStep {
        command: command.to_owned(),
        params,
        name,
    }
}

fn host_type_name(token_type: TokenType) -> &'static str {
    match token_type {
        TokenType::Color => "color",
        TokenType::Dimension | TokenType::Number => "number",
        TokenType::String => "string",
        TokenType::Boolean => "boolean",
    }
}

fn effective(document: &Document, token: EntityId, mode: EntityId) -> Option<PropertyValue> {
    let collection = document.token_collection_of(token)?;
    let base = &document.tokens.get(&token)?.value;
    let member = collection.tokens.get(&token)?;
    Some(if mode == collection.default_mode {
        base.clone()
    } else {
        member.mode_values.get(&mode).unwrap_or(base).clone()
    })
}

struct PlanContext {
    /// NUIF token id → host variable id or `$ref` object.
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
                        "alias target {target} at {pointer} is not a planned variable"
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
            let ready =
                collection
                    .modes
                    .iter()
                    .all(|mode| match effective(document, *id, mode.id) {
                        Some(PropertyValue::Token(target)) => {
                            !new_tokens.contains(&target) || placed.contains(&target)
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
            // Aliases to tokens created in a later collection; `$ref` names
            // are reserved up front, so keep a stable order.
            ordered.append(&mut pending);
        }
    }
    ordered
}

/// Plans steps with default [`HostOptions`].
///
/// # Errors
///
/// As [`plan_variables_with`].
pub fn plan_variables(
    document: &Document,
    snapshot: &VariablesSnapshot,
    correspondence: &VariablesCorrespondence,
) -> Result<VariablesPlan, AdapterError> {
    plan_variables_with(document, snapshot, correspondence, &HostOptions::default())
}

fn scoped(document: &Document, keep: &Document) -> Document {
    let mut scoped = document.clone();
    scoped
        .token_collections
        .retain(|id, _| keep.token_collections.contains_key(id));
    scoped.tokens.retain(|id, _| keep.tokens.contains_key(id));
    for collection in scoped.token_collections.values_mut() {
        collection
            .tokens
            .retain(|id, _| keep.tokens.contains_key(id));
    }
    scoped
}

/// Plans `figcraft-cli run` steps that make the host variables equal `document`.
///
/// Existing collections are renamed, and their modes renamed, added and
/// reordered as needed; existing variables are renamed (or, with
/// `names_from_code_syntax`, receive `codeSyntax.WEB`) and updated per mode
/// with `variable.set`; missing collections and variables are created. Host
/// collections and variables absent from `document` are refused unless
/// `retain_unmanaged` leaves them untouched or `allow_deletions` deletes them.
/// The plan is applied to a simulated copy of the snapshot and re-imported; it
/// is returned only when that re-import equals `document`.
///
/// # Errors
///
/// Rejects documents with entity content, mode selections or flat tokens,
/// refused host changes, type changes, values without an exact `f32`
/// representation and any plan that does not re-import to `document`.
#[expect(
    clippy::too_many_lines,
    reason = "plan stages stay together so each refusal is auditable"
)]
pub fn plan_variables_with(
    document: &Document,
    snapshot: &VariablesSnapshot,
    correspondence: &VariablesCorrespondence,
    options: &HostOptions,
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
    let current = import_snapshot_with(snapshot, correspondence, options)?;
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

    let mut steps = Vec::new();
    let mut created = Vec::new();
    let mut created_modes: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut planned = mapping.clone();
    planned.document = Some(document.id);

    for (nuif_id, host) in &host_collection_of {
        if document.token_collections.contains_key(nuif_id) {
            continue;
        }
        if options.allow_deletions {
            steps.push(step(
                "variable.deleteCollection",
                json!({ "collection": host.id }),
                None,
            ));
        } else if !options.retain_unmanaged {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "collection {} is not in the document",
                host.id
            )));
        }
    }
    for (nuif_id, host) in &host_variable_of {
        let managed_collection = document
            .token_collections
            .contains_key(&mapping.collections[&host.collection]);
        if document.tokens.contains_key(nuif_id) || !managed_collection {
            continue;
        }
        if options.allow_deletions {
            steps.push(step(
                "variable.delete",
                json!({ "variable": host.id }),
                None,
            ));
        } else if !options.retain_unmanaged {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "variable {} is not in the document",
                host.id
            )));
        }
    }

    let new_tokens: BTreeSet<EntityId> = document
        .tokens
        .keys()
        .filter(|id| !options.skip_unlinked && !host_variable_of.contains_key(id))
        .copied()
        .collect();
    let mut context = PlanContext {
        variable_refs: host_variable_of
            .iter()
            .filter(|(id, _)| document.tokens.contains_key(id))
            .map(|(id, variable)| (*id, json!(variable.id)))
            .collect(),
    };
    let mut new_names: BTreeMap<EntityId, String> = BTreeMap::new();
    for id in &new_tokens {
        let name = format!("v{}", new_names.len());
        context.variable_refs.insert(*id, json!({ "$ref": name }));
        new_names.insert(*id, name);
    }

    let mut fidelity = Vec::new();
    let mut correspondences = Vec::new();
    for (index, (collection_id, collection)) in document.token_collections.iter().enumerate() {
        if options.skip_unlinked && !host_collection_of.contains_key(collection_id) {
            continue;
        }
        let mode_names: Vec<&str> = collection
            .modes
            .iter()
            .map(|mode| mode.name.as_str())
            .collect();
        // NUIF mode whose current host values an added mode copies.
        let mut copy_source = collection.default_mode;
        let collection_ref = if let Some(host) = host_collection_of.get(collection_id) {
            if host.name != collection.name {
                steps.push(step(
                    "variable.renameCollection",
                    json!({ "collection": host.id, "name": collection.name }),
                    None,
                ));
            }
            // (mode reference, NUIF mode id, current name)
            let mut order: Vec<(String, EntityId, String)> = Vec::new();
            for mode in &host.modes {
                let nuif_mode = mapping.modes[&mode.id];
                if collection.has_mode(nuif_mode) {
                    order.push((mode.id.clone(), nuif_mode, mode.name.clone()));
                } else if options.allow_deletions {
                    steps.push(step(
                        "variable.removeMode",
                        json!({ "collection": host.id, "mode": mode.id }),
                        None,
                    ));
                } else {
                    return Err(AdapterError::UnsupportedHostChange(format!(
                        "mode {} of collection {} is not in the document",
                        mode.name, host.id
                    )));
                }
            }
            if let Some((_, first, _)) = order.first() {
                copy_source = *first;
            }
            for (reference, nuif_mode, name) in &mut order {
                let wanted = collection
                    .modes
                    .iter()
                    .find(|mode| mode.id == *nuif_mode)
                    .map(|mode| mode.name.clone())
                    .unwrap_or_default();
                if *name != wanted {
                    steps.push(step(
                        "variable.renameMode",
                        json!({ "collection": host.id, "mode": reference, "name": wanted }),
                        None,
                    ));
                    *name = wanted;
                }
            }
            for mode in &collection.modes {
                if order.iter().any(|(_, id, _)| *id == mode.id) {
                    continue;
                }
                let placeholder = format!("{PLAN_MODE_PREFIX}{}", mode.id);
                created.push((steps.len(), placeholder.clone()));
                steps.push(step(
                    "variable.addMode",
                    json!({ "collection": host.id, "name": mode.name }),
                    None,
                ));
                planned.modes.insert(placeholder.clone(), mode.id);
                order.push((placeholder, mode.id, mode.name.clone()));
            }
            for (target, mode) in collection.modes.iter().enumerate() {
                let position = order
                    .iter()
                    .position(|(_, id, _)| *id == mode.id)
                    .ok_or(AdapterError::PlanMismatch)?;
                if position != target {
                    steps.push(step(
                        "variable.moveMode",
                        json!({ "collection": host.id, "mode": mode.name, "to": target }),
                        None,
                    ));
                    let entry = order.remove(position);
                    order.insert(target, entry);
                }
            }
            json!(host.id)
        } else {
            let name = format!("c{index}");
            let placeholder = format!("{PLAN_COLLECTION_PREFIX}{collection_id}");
            created.push((steps.len(), placeholder.clone()));
            steps.push(step(
                "variable.createCollection",
                json!({ "name": collection.name, "modes": mode_names }),
                Some(name.clone()),
            ));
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
            let pointer = format!("/tokens/{token_id}");
            let values: Vec<PropertyValue> = collection
                .modes
                .iter()
                .map(|mode| effective(document, token_id, mode.id))
                .collect::<Option<_>>()
                .ok_or(AdapterError::PlanMismatch)?;
            let web = format!("var(--{})", token.name);
            if let Some(host) = host_variable_of.get(&token_id) {
                let current_collection = current
                    .document
                    .token_collection_of(token_id)
                    .ok_or(AdapterError::PlanMismatch)?;
                if current_collection.tokens[&token_id].token_type != member.token_type {
                    return Err(AdapterError::UnsupportedHostChange(format!(
                        "variable {} changes type",
                        host.id
                    )));
                }
                if options.names_from_code_syntax {
                    if host.code_syntax.get("WEB") != Some(&web) {
                        steps.push(step(
                            "variable.update",
                            json!({ "variable": host.id, "codeSyntax": { "WEB": web } }),
                            None,
                        ));
                    }
                } else if host.name != token.name {
                    steps.push(step(
                        "variable.update",
                        json!({ "variable": host.id, "name": token.name }),
                        None,
                    ));
                }
                for (mode, value) in collection.modes.iter().zip(&values) {
                    let source_mode = if current_collection.has_mode(mode.id) {
                        mode.id
                    } else {
                        copy_source
                    };
                    let (desired, present) = if options.resolved_values {
                        let resolve =
                            |document: &Document, collection: EntityId, mode: EntityId| {
                                resolve_token_value(
                                    document,
                                    token_id,
                                    &BTreeMap::from([(collection, mode)]),
                                )
                                .cloned()
                                .map_err(|_| AdapterError::PlanMismatch)
                            };
                        (
                            resolve(document, *collection_id, mode.id)?,
                            resolve(&current.document, current_collection.id, source_mode)?,
                        )
                    } else {
                        (
                            value.clone(),
                            effective(&current.document, token_id, source_mode)
                                .ok_or(AdapterError::PlanMismatch)?,
                        )
                    };
                    let value = &desired;
                    if present != *value {
                        steps.push(step(
                            "variable.set",
                            json!({
                                "variable": host.id,
                                "mode": mode.name,
                                "value": context.host_value(value, &pointer)?,
                            }),
                            None,
                        ));
                    }
                }
                correspondences.push(HostCorrespondenceRecord {
                    target: CorrespondenceTarget::Token { id: token_id },
                    host_object_id: host.id.clone(),
                    host_property: None,
                });
            } else if options.skip_unlinked {
                continue;
            } else {
                let name = new_names[&token_id].clone();
                let placeholder = format!("{PLAN_VARIABLE_PREFIX}{token_id}");
                let mut host_values = serde_json::Map::new();
                for (mode, value) in collection.modes.iter().zip(&values) {
                    host_values.insert(mode.name.clone(), context.host_value(value, &pointer)?);
                }
                created.push((steps.len(), placeholder.clone()));
                steps.push(step(
                    "variable.create",
                    json!({
                        "collection": collection_ref,
                        "name": token.name,
                        "type": host_type_name(member.token_type),
                        "values": host_values,
                    }),
                    Some(name.clone()),
                ));
                let mut update = json!({
                    "variable": { "$ref": name },
                    "codeSyntax": { "WEB": web },
                });
                if member.token_type == TokenType::Dimension {
                    update["scopes"] = json!(CREATED_DIMENSION_SCOPES);
                }
                steps.push(step("variable.update", update, None));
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

    if let Some(id) = steps.iter().find_map(library_target) {
        return Err(AdapterError::UnsupportedHostChange(format!(
            "{id} is a library copy and read-only in this file; plan against the library's own file and accept the update"
        )));
    }
    let simulated = simulate(snapshot, &steps, &created, &created_modes)?;
    let reimported = import_snapshot_with(&simulated, &planned, options)?;
    if options.resolved_values || options.skip_unlinked {
        verify_resolved(
            document,
            &reimported.document,
            &host_variable_of,
            &new_tokens,
        )?;
    } else {
        let mut expected = document.clone();
        expected.collapse_redundant_mode_values();
        let mut observed = scoped(&reimported.document, &expected);
        observed.normalize_schema_version();
        if observed != expected {
            return Err(AdapterError::PlanMismatch);
        }
    }
    let report: HostAdapterReport =
        host_report(document, HostDirection::Export, fidelity, correspondences)?;
    Ok(VariablesPlan {
        steps,
        planned_correspondence: planned,
        created,
        created_modes,
        report,
    })
}

/// Whether a host id names a library copy. `FigCraft` prefixes the ids of
/// collections and variables copied from a library with the library id
/// (`<library>:VariableID:4:13`); local ids start with `VariableCollectionId:`
/// or `VariableID:`.
#[must_use]
pub fn is_library_id(id: &str) -> bool {
    !(id.starts_with("VariableCollectionId:")
        || id.starts_with("VariableID:")
        || id.starts_with("nuif-plan:"))
        && (id.contains(":VariableCollectionId:") || id.contains(":VariableID:"))
}

fn library_target(step: &CommandStep) -> Option<String> {
    ["collection", "variable"].into_iter().find_map(|key| {
        step.params
            .get(key)
            .and_then(Value::as_str)
            .filter(|id| is_library_id(id))
            .map(str::to_owned)
    })
}

/// Every planned token resolves to the same literal in every mode of its
/// collection in `document` and in the re-imported host state.
fn verify_resolved(
    document: &Document,
    reimported: &Document,
    linked: &BTreeMap<EntityId, &HostVariable>,
    created: &BTreeSet<EntityId>,
) -> Result<(), AdapterError> {
    for token in document.tokens.keys() {
        if !linked.contains_key(token) && !created.contains(token) {
            continue;
        }
        let collection = document
            .token_collection_of(*token)
            .ok_or(AdapterError::PlanMismatch)?;
        for mode in &collection.modes {
            let modes = BTreeMap::from([(collection.id, mode.id)]);
            let expected = resolve_token_value(document, *token, &modes);
            let observed = resolve_token_value(reimported, *token, &modes);
            match (expected, observed) {
                (Ok(expected), Ok(observed)) if expected == observed => {}
                _ => return Err(AdapterError::PlanMismatch),
            }
        }
    }
    Ok(())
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
                    .map(|value| f64::from(host_f32(value)))
            };
            Some(json!({ "type": "color", "value": {
                "r": component("r")?, "g": component("g")?, "b": component("b")?, "a": component("a")?,
            }}))
        }
        _ => None,
    }
}

fn find_mode<'a>(collection: &'a HostCollection, reference: &str) -> Option<&'a HostMode> {
    collection
        .modes
        .iter()
        .find(|mode| mode.id == reference)
        .or_else(|| collection.modes.iter().find(|mode| mode.name == reference))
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
        let collection_index = |state: &VariablesSnapshot| {
            resolve_reference(&params["collection"], &names).and_then(|id| {
                state
                    .collections
                    .iter()
                    .position(|collection| collection.id == id)
            })
        };
        match step.command.as_str() {
            "variable.createCollection" => {
                let id = (*placeholders.get(&index).ok_or_else(|| fail(index))?).to_owned();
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
            "variable.renameCollection" => {
                let position = collection_index(&state).ok_or_else(|| fail(index))?;
                params["name"]
                    .as_str()
                    .ok_or_else(|| fail(index))?
                    .clone_into(&mut state.collections[position].name);
            }
            "variable.deleteCollection" => {
                let position = collection_index(&state).ok_or_else(|| fail(index))?;
                let removed = state.collections.remove(position);
                let gone: BTreeSet<String> = state
                    .variables
                    .iter()
                    .filter(|variable| variable.collection == removed.id)
                    .map(|variable| variable.id.clone())
                    .collect();
                state
                    .variables
                    .retain(|variable| variable.collection != removed.id);
                if aliases_any(&state, &gone) {
                    return Err(fail(index));
                }
            }
            "variable.addMode" => {
                let position = collection_index(&state).ok_or_else(|| fail(index))?;
                let id = (*placeholders.get(&index).ok_or_else(|| fail(index))?).to_owned();
                let collection = &mut state.collections[position];
                let source = collection
                    .modes
                    .first()
                    .ok_or_else(|| fail(index))?
                    .id
                    .clone();
                collection.modes.push(HostMode {
                    id: id.clone(),
                    name: params["name"].as_str().unwrap_or_default().to_owned(),
                });
                let collection_id = collection.id.clone();
                for variable in &mut state.variables {
                    if variable.collection == collection_id {
                        let value = variable
                            .values
                            .get(&source)
                            .cloned()
                            .ok_or_else(|| fail(index))?;
                        variable.values.insert(id.clone(), value);
                    }
                }
            }
            "variable.renameMode" | "variable.removeMode" | "variable.moveMode" => {
                let position = collection_index(&state).ok_or_else(|| fail(index))?;
                let reference = params["mode"].as_str().ok_or_else(|| fail(index))?;
                let mode_id = find_mode(&state.collections[position], reference)
                    .ok_or_else(|| fail(index))?
                    .id
                    .clone();
                let collection = &mut state.collections[position];
                let mode_position = collection
                    .modes
                    .iter()
                    .position(|mode| mode.id == mode_id)
                    .ok_or_else(|| fail(index))?;
                match step.command.as_str() {
                    "variable.renameMode" => params["name"]
                        .as_str()
                        .ok_or_else(|| fail(index))?
                        .clone_into(&mut collection.modes[mode_position].name),
                    "variable.removeMode" => {
                        if collection.modes.len() == 1 {
                            return Err(fail(index));
                        }
                        collection.modes.remove(mode_position);
                        let collection_id = collection.id.clone();
                        for variable in &mut state.variables {
                            if variable.collection == collection_id {
                                variable.values.remove(&mode_id);
                            }
                        }
                    }
                    _ => {
                        let target = params["to"]
                            .as_u64()
                            .and_then(|to| usize::try_from(to).ok())
                            .filter(|to| *to < collection.modes.len())
                            .ok_or_else(|| fail(index))?;
                        let mode = collection.modes.remove(mode_position);
                        collection.modes.insert(target, mode);
                    }
                }
            }
            "variable.create" => {
                let id = (*placeholders.get(&index).ok_or_else(|| fail(index))?).to_owned();
                let position = collection_index(&state).ok_or_else(|| fail(index))?;
                let collection = state.collections[position].clone();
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
                    collection: collection.id,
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
            "variable.delete" => {
                let id =
                    resolve_reference(&params["variable"], &names).ok_or_else(|| fail(index))?;
                state.variables.retain(|variable| variable.id != id);
                if aliases_any(&state, &BTreeSet::from([id])) {
                    return Err(fail(index));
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
                        .and_then(|collection| find_mode(collection, mode_name))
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

fn aliases_any(state: &VariablesSnapshot, targets: &BTreeSet<String>) -> bool {
    state.variables.iter().any(|variable| {
        variable.values.values().any(|value| {
            value.get("type").and_then(Value::as_str) == Some("alias")
                && value
                    .get("value")
                    .and_then(Value::as_str)
                    .is_some_and(|target| targets.contains(target))
        })
    })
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
        } else if let Some(entity) = bound.modes.remove(placeholder) {
            bound.modes.insert(host_id, entity);
        } else {
            return Err(AdapterError::ResultMismatch(format!(
                "placeholder {placeholder} is not planned"
            )));
        }
    }
    Ok(bound)
}
