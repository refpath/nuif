//! `nuif-figcraft-nodes-0`: `FigCraft` layer trees of frames (freeform or stack
//! auto layout), rectangles, ellipses and plain single-style text with linked
//! fonts (RFC 0017), with fixed, hug or fill sizing and at most one solid fill.
//! Other layer types are carried as opaque `Unknown` entities that plans never
//! change. Identity lives in each layer's `pluginData["nuif.id"]`.

use crate::plan::CommandStep;
use crate::saved::SavedSupplement;
use crate::{AdapterError, HostOptions, derived_id, host_report};
use nuif_adapter::{
    CorrespondenceTarget, FidelityEntry, HostAdapterReport, HostCorrespondenceRecord, HostDirection,
};
use nuif_core::{
    Align, Asset, AssetId, AssetKind, AssetPortability, BindingField, Color, ColorSpace,
    ComponentDefinition, ComponentParameter, ComponentVariant, CornerRadii, Document, Edges,
    Entity, EntityId, EntityKind, Fidelity, FlowDirection, FontAsset, FontFaceName, InstanceState,
    LayoutFamily, LayoutStyle, LeadingModel, LineHeightRule, LineHeightSnap, MainAlign,
    OpaqueEncoding, OpaquePayload, Override, OverrideValue, ParameterKind, ParameterValue, Point,
    Severity, ShapeKind, SizeIntent, StackWrap, Stroke, StrokeAlign, TextAlign, TextContent,
    TextLength, TextOverflow, TextStyle, TextVerticalAlign, TextWrap, UnknownKind, validate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const NODES_PROFILE_NAME: &str = "nuif-figcraft-nodes-0";
/// `pluginData` key that holds a layer's NUIF entity id.
pub const NUIF_ID_KEY: &str = "nuif.id";
/// Namespace of opaque `Unknown` entities that carry unsupported layer types.
pub const OPAQUE_NAMESPACE: &str = "org.figcraft.node";
pub const MAX_NODE_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_NODES: usize = 8_192;
const PLAN_NODE_PREFIX: &str = "nuif-plan:node:";

/// Root layers as returned by `node.get`, in page order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeSnapshot {
    pub roots: Vec<Value>,
}

/// Persistent mapping from `FigCraft` layer ids to NUIF entity ids.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct NodeCorrespondence {
    pub document: Option<EntityId>,
    pub nodes: BTreeMap<String, EntityId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedNodes {
    pub document: Document,
    pub correspondence: NodeCorrespondence,
    /// Host layers whose `nuif.id` is absent, malformed or duplicated; plans
    /// write their (re)assigned id.
    pub repaired: Vec<String>,
    pub report: HostAdapterReport,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodePlan {
    pub steps: Vec<CommandStep>,
    pub planned_correspondence: NodeCorrespondence,
    /// Step index and placeholder host id of every created layer.
    pub created: Vec<(usize, String)>,
    pub report: HostAdapterReport,
}

/// Parses a bounded node snapshot: a `{"roots": [...]}` object, one
/// `node.get` result, or an array of them.
///
/// # Errors
///
/// Rejects oversized and malformed input.
pub fn parse_node_snapshot(bytes: &[u8]) -> Result<NodeSnapshot, AdapterError> {
    if bytes.len() > MAX_NODE_SNAPSHOT_BYTES {
        return Err(AdapterError::SnapshotTooLarge);
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| AdapterError::SnapshotSyntax(error.to_string()))?;
    Ok(match value {
        Value::Object(ref object) if object.contains_key("roots") => serde_json::from_value(value)
            .map_err(|error| AdapterError::SnapshotSyntax(error.to_string()))?,
        Value::Array(roots) => NodeSnapshot { roots },
        root => NodeSnapshot { roots: vec![root] },
    })
}

/// `node.get` reports the children of set variants and nested instances only
/// as `childCount`; a snapshot may carry those layers as separate results.
/// Each shallow layer is replaced by the separate result with its id, and
/// results merged this way are no longer roots.
#[must_use]
pub fn complete_snapshot(snapshot: &NodeSnapshot) -> NodeSnapshot {
    fn fill(node: &mut Value, index: &BTreeMap<String, Value>, depth: usize) {
        if depth > 64 {
            return;
        }
        let shallow = node.get("children").is_none() && node.get("childCount").is_some();
        if shallow
            && let Some(full) = host_id(node).ok().and_then(|id| index.get(&id))
            && full.get("children").is_some()
        {
            *node = full.clone();
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                fill(child, index, depth + 1);
            }
        }
    }
    fn nested(node: &Value, out: &mut BTreeSet<String>) {
        for child in children(node) {
            if let Ok(id) = host_id(child) {
                out.insert(id);
            }
            nested(child, out);
        }
    }
    let index: BTreeMap<String, Value> = snapshot
        .roots
        .iter()
        .filter_map(|root| Some((host_id(root).ok()?, root.clone())))
        .collect();
    let mut roots = snapshot.roots.clone();
    for root in &mut roots {
        fill(root, &index, 0);
    }
    let mut inner = BTreeSet::new();
    for root in &roots {
        nested(root, &mut inner);
    }
    roots.retain(|root| host_id(root).is_ok_and(|id| !inner.contains(&id)));
    NodeSnapshot { roots }
}

fn host_id(node: &Value) -> Result<String, AdapterError> {
    node.get("id")
        .and_then(|id| {
            id.as_u64()
                .map(|id| id.to_string())
                .or_else(|| id.as_str().map(str::to_owned))
        })
        .ok_or_else(|| AdapterError::InvalidSnapshot("a layer has no id".to_owned()))
}

fn node_type(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

fn children(node: &Value) -> &[Value] {
    node.get("children")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn supported_type(kind: &str) -> bool {
    matches!(kind, "FRAME" | "SECTION" | "RECTANGLE" | "ELLIPSE")
}

fn layout_mode(node: &Value) -> &str {
    node.pointer("/layout/mode")
        .and_then(Value::as_str)
        .unwrap_or("none")
}

struct Walked<'a> {
    node: &'a Value,
    id: String,
    parent: Option<String>,
    /// Whether the parent lays this layer out (stack auto layout).
    in_flow: bool,
    alternate_root: bool,
}

fn walk<'a>(
    node: &'a Value,
    parent: Option<&Value>,
    components: &BTreeSet<String>,
    out: &mut Vec<Walked<'a>>,
) -> Result<(), AdapterError> {
    if out.len() >= MAX_NODES {
        return Err(AdapterError::InvalidSnapshot(format!(
            "more than {MAX_NODES} layers"
        )));
    }
    let id = host_id(node)?;
    let parent_id = parent.map(host_id).transpose()?;
    let in_flow = parent.is_some_and(|parent| {
        matches!(layout_mode(parent), "vertical" | "horizontal")
            && node.get("absolute").and_then(Value::as_bool) != Some(true)
    });
    out.push(Walked {
        node,
        id,
        parent: parent_id,
        in_flow,
        alternate_root: false,
    });
    let mapped_component = host_id(node).is_ok_and(|id| components.contains(&id));
    if node_type(node) == "COMPONENT_SET" && mapped_component {
        // A mapped set is one component whose definition tree is its default
        // variant's layers.
        if let Some(default) = children(node).first() {
            let set_id = host_id(node)?;
            let variant_id = host_id(default)?;
            let start = out.len();
            for child in children(default) {
                walk(child, Some(default), components, out)?;
            }
            for item in &mut out[start..] {
                if item.parent.as_deref() == Some(variant_id.as_str()) {
                    item.parent = Some(set_id.clone());
                }
            }
            for variant in children(node)
                .iter()
                .skip(1)
                .filter(|variant| structural_variant(default, variant))
            {
                out.push(Walked {
                    node: variant,
                    id: host_id(variant)?,
                    parent: Some(set_id.clone()),
                    in_flow: false,
                    alternate_root: true,
                });
                for child in children(variant) {
                    walk(child, Some(variant), components, out)?;
                }
            }
        }
        return Ok(());
    }
    let descend =
        supported_type(node_type(node)) || node_type(node) == "COMPONENT" && mapped_component;
    if descend {
        for child in children(node) {
            walk(child, Some(node), components, out)?;
        }
    }
    Ok(())
}

/// Property definitions of a standalone component (RFC 0018), when every one
/// is a boolean or text property.
fn component_definition(node: &Value) -> Option<ComponentDefinition> {
    component_definition_with(node, &|host| Some(derived_id("component", host)))
}

/// Host id of a component reference in a property value.
fn component_reference(value: &Value) -> Option<String> {
    value
        .as_u64()
        .map(|id| id.to_string())
        .or_else(|| value.as_str().map(str::to_owned))
}

/// [`component_definition`] with instance-swap defaults resolved to entity
/// ids by `resolve`.
fn component_definition_with(
    node: &Value,
    resolve: &dyn Fn(&str) -> Option<EntityId>,
) -> Option<ComponentDefinition> {
    let mut parameters = Vec::new();
    if let Some(definitions) = node.get("componentPropertyDefinitions") {
        for (name, definition) in definitions.as_object()? {
            let kind = match (
                definition.get("type").and_then(Value::as_str),
                definition.get("default"),
            ) {
                (Some("boolean"), Some(Value::Bool(default))) => {
                    ParameterKind::Boolean { default: *default }
                }
                (Some("text"), Some(Value::String(default))) => ParameterKind::Text {
                    default: default.clone(),
                },
                (Some("instanceSwap"), Some(default)) => ParameterKind::Component {
                    default: resolve(&component_reference(default)?)?,
                },
                (Some("slot"), None) => ParameterKind::Slot {
                    preferred: match definition.get("preferred") {
                        None => Vec::new(),
                        Some(preferred) => preferred
                            .as_array()?
                            .iter()
                            .map(|target| resolve(&component_reference(target)?))
                            .collect::<Option<_>>()?,
                    },
                },
                _ => return None,
            };
            parameters.push(ComponentParameter {
                name: name.clone(),
                kind,
            });
        }
    }
    Some(ComponentDefinition {
        parameters,
        variants: Vec::new(),
    })
}

/// Layer ids of components this profile maps: standalone (not in a set),
/// reachable through frames, not inside another component, and with only
/// boolean and text properties.
fn mappable_components(
    roots: &[Value],
    token_of: &dyn Fn(&str) -> Option<EntityId>,
) -> BTreeSet<String> {
    fn scan(
        node: &Value,
        in_component: bool,
        token_of: &dyn Fn(&str) -> Option<EntityId>,
        out: &mut BTreeSet<String>,
    ) {
        match node_type(node) {
            "FRAME" | "SECTION" => {
                for child in children(node) {
                    scan(child, in_component, token_of, out);
                }
            }
            "COMPONENT" if !in_component && component_definition(node).is_some() => {
                if let Ok(id) = host_id(node) {
                    out.insert(id);
                }
                for child in children(node) {
                    scan(child, true, token_of, out);
                }
            }
            // A fitting set maps as one component (RFC 0018 variants).
            "COMPONENT_SET" if !in_component => {
                // Swapped nested components are checked once the mapped
                // set is known (below).
                if let Ok(shape) = set_shape(node, token_of, &|_| Some(EntityId::new(1)))
                    && let Ok(id) = host_id(node)
                {
                    out.insert(id);
                    for child in children(shape.default) {
                        scan(child, true, token_of, out);
                    }
                }
            }
            _ => {}
        }
    }
    let mut out = BTreeSet::new();
    for root in roots {
        scan(root, false, token_of, &mut out);
    }
    // Instance-swap defaults must name a mapped component or a variant of a
    // mapped set; drop components whose defaults do not, until none change.
    let mut nodes: BTreeMap<String, &Value> = BTreeMap::new();
    let mut stack: Vec<&Value> = roots.iter().collect();
    while let Some(node) = stack.pop() {
        if nodes.len() > MAX_NODES * 4 {
            break;
        }
        if let Ok(id) = host_id(node) {
            nodes.insert(id, node);
        }
        stack.extend(children(node));
    }
    loop {
        let resolvable = |id: &str| {
            out.contains(id)
                || nodes.values().any(|set| {
                    node_type(set) == "COMPONENT_SET"
                        && host_id(set).is_ok_and(|set| out.contains(&set))
                        && children(set)
                            .iter()
                            .any(|variant| host_id(variant).ok().as_deref() == Some(id))
                })
        };
        let component_of = |id: &str| resolvable(id).then_some(EntityId::new(1));
        let failing: Vec<String> = out
            .iter()
            .filter(|id| {
                nodes.get(id.as_str()).is_some_and(|node| {
                    if node_type(node) == "COMPONENT_SET"
                        && set_shape(node, token_of, &component_of).is_err()
                    {
                        return true;
                    }
                    let node = if node_type(node) == "COMPONENT_SET" {
                        children(node).first().unwrap_or(node)
                    } else {
                        node
                    };
                    component_definition_with(node, &component_of).is_none()
                })
            })
            .cloned()
            .collect();
        if failing.is_empty() {
            return out;
        }
        for id in failing {
            out.remove(&id);
        }
    }
}

/// Variant property values parsed from a variant name such as
/// `Size=Large, State=Hover`, in name order.
fn variant_values(name: &str) -> Option<Vec<(String, String)>> {
    let mut values = Vec::new();
    for part in name.split(',') {
        let (property, value) = part.split_once('=')?;
        let (property, value) = (property.trim(), value.trim());
        if property.is_empty() || value.is_empty() {
            return None;
        }
        values.push((property.to_owned(), value.to_owned()));
    }
    Some(values)
}

/// Overrides that turn nested instance `source` into `node`: another
/// component (swap), other variant values and other property values. A
/// swapped instance must show the same property values; bindings and other
/// overrides must match.
fn nested_instance_overrides(
    source: &Value,
    node: &Value,
    path: &[EntityId],
    component_of: &dyn Fn(&str) -> Option<EntityId>,
    recorded_only: bool,
) -> Result<Vec<Override>, String> {
    let mismatch = || "nested instances differ beyond component and property values".to_owned();
    if source.get("boundVariables") != node.get("boundVariables")
        || style_references(source) != style_references(node)
    {
        return Err(mismatch());
    }
    let resolve = |layer: &Value| main_component(layer).and_then(|main| component_of(&main));
    let before = resolve(source).ok_or_else(mismatch)?;
    let after = resolve(node).ok_or_else(mismatch)?;
    let mut out = Vec::new();
    let mut push = |value: OverrideValue| {
        out.push(Override {
            path: path.to_vec(),
            value,
        });
    };
    let empty = Map::new();
    let properties = |layer: &Value| {
        layer
            .get("componentProperties")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_else(|| empty.clone())
    };
    let (shown_before, shown_after) = (properties(source), properties(node));
    // In an instance, FigCraft records an explicit swap as the `component`
    // group and explicit values as `props`; other differences follow the
    // instance's own properties.
    let recorded = |group: &str| {
        !recorded_only
            || node
                .get("overrides")
                .and_then(Value::as_array)
                .is_some_and(|groups| groups.iter().any(|item| item == group))
    };
    if before != after && !recorded("component") {
        return Ok(out);
    }
    if before == after && !recorded("props") {
        return Ok(out);
    }
    if before != after {
        if shown_before != shown_after {
            return Err(mismatch());
        }
        push(OverrideValue::Component(after));
        return Ok(out);
    }
    let values = |layer: &Value| {
        layer
            .get("mainComponentName")
            .and_then(Value::as_str)
            .and_then(variant_values)
            .unwrap_or_default()
    };
    let previous = values(source);
    for (name, value) in values(node) {
        if !previous.contains(&(name.clone(), value.clone())) {
            push(OverrideValue::Parameter {
                name,
                value: ParameterValue::Enum(value),
            });
        }
    }
    for (name, value) in &shown_after {
        if shown_before.get(name) == Some(value) {
            continue;
        }
        let value = match value {
            Value::Bool(value) => ParameterValue::Boolean(*value),
            Value::String(value) => ParameterValue::Text(value.clone()),
            other => ParameterValue::Component(
                component_reference(other)
                    .and_then(|host| component_of(&host))
                    .ok_or_else(mismatch)?,
            ),
        };
        push(OverrideValue::Parameter {
            name: name.clone(),
            value,
        });
    }
    Ok(out)
}

/// Removes literal overrides whose properties are all bound by a binding
/// override on the same layer: the binding determines them.
fn drop_bound_literals(overrides: &mut Vec<Override>) {
    let bound: BTreeSet<(Vec<EntityId>, nuif_core::BoundProperty)> = overrides
        .iter()
        .filter_map(|item| match item.value {
            OverrideValue::Binding {
                property,
                token: Some(_),
            } => Some((item.path.clone(), property)),
            _ => None,
        })
        .collect();
    overrides.retain(|item| {
        let properties = item.value.bound_properties();
        properties.is_empty()
            || !properties
                .iter()
                .all(|property| bound.contains(&(item.path.clone(), *property)))
    });
}

/// Host ids to NUIF ids while comparing layers: definition layers, variables
/// (to tokens) and components (for swapped nested instances).
struct Resolvers<'a> {
    definition: &'a dyn Fn(&Value) -> Option<EntityId>,
    token: &'a dyn Fn(&str) -> Option<EntityId>,
    component: &'a dyn Fn(&str) -> Option<EntityId>,
}

/// Binding overrides for the `boundVariables` fields where `node` differs
/// from `source`; `Err` when a field or variable does not map.
fn binding_overrides(
    source: &Value,
    node: &Value,
    path: &[EntityId],
    token_of: &dyn Fn(&str) -> Option<EntityId>,
) -> Result<Vec<Override>, String> {
    let empty = Map::new();
    let before = source
        .get("boundVariables")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let after = node
        .get("boundVariables")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let text = node_type(node) == "TEXT";
    let mut out = Vec::new();
    for field in before.keys().chain(after.keys()) {
        if before.get(field) == after.get(field) {
            continue;
        }
        let properties = bound_properties_of(field, text);
        if properties.is_empty() {
            return Err(format!(
                "a variable binding of {field} is outside the profile"
            ));
        }
        let token = match after.get(field).and_then(Value::as_str) {
            Some(variable) => Some(
                token_of(variable).ok_or_else(|| format!("variable {variable} is not mapped"))?,
            ),
            None => None,
        };
        for property in properties {
            let item = Override {
                path: path.to_vec(),
                value: OverrideValue::Binding {
                    property: *property,
                    token,
                },
            };
            if !out.contains(&item) {
                out.push(item);
            }
        }
    }
    Ok(out)
}

/// Overrides that turn the default variant's tree into `variant`'s, with
/// definition ids from `id_of`; `Err` when the trees do not correspond one
/// to one or differ in properties overrides cannot express.
#[expect(
    clippy::too_many_lines,
    reason = "one comparison per mapped property keeps every mismatch next to its override"
)]
fn variant_overrides(
    default: &Value,
    variant: &Value,
    root: bool,
    in_flow: bool,
    resolve: &Resolvers<'_>,
    out: &mut Vec<Override>,
    faces: &mut Vec<FontFaceName>,
) -> Result<(), String> {
    let mismatch = || "variants do not correspond one to one".to_owned();
    let nested = node_type(default) == "INSTANCE";
    // Named styles may differ: the values they give are compared below and
    // the references are kept with the component (`variant_styles`).
    if node_type(default) != node_type(variant)
        || (!nested && children(default).len() != children(variant).len())
        || unsupported_properties(default) != unsupported_properties(variant)
    {
        return Err(mismatch());
    }
    let path = if root {
        Vec::new()
    } else {
        vec![(resolve.definition)(default).ok_or_else(mismatch)?]
    };
    if !nested {
        out.extend(binding_overrides(default, variant, &path, resolve.token)?);
    }
    let mut push = |value: OverrideValue| {
        out.push(Override {
            path: path.clone(),
            value,
        });
    };
    match node_type(default) {
        "TEXT" => {
            let (before, _) = plain_text(default)?;
            let (after, face) = plain_text(variant)?;
            if before != after {
                faces.push(face);
                push(OverrideValue::Text(after));
            }
        }
        "FRAME" | "COMPONENT" | "RECTANGLE" | "ELLIPSE" => {
            if fill(default)? != fill(variant)? {
                push(OverrideValue::Fill(fill(variant)?));
            }
            if layout_of(default) != layout_of(variant) {
                push(OverrideValue::Layout(layout_of(variant)));
            }
            if corner_radius(default)? != corner_radius(variant)? {
                push(OverrideValue::CornerRadius(corner_radius(variant)?));
            }
            if stroke(default)? != stroke(variant)? {
                push(OverrideValue::Stroke(stroke(variant)?));
            }
            if default.get("clip") != variant.get("clip") {
                push(OverrideValue::ClipContent(
                    variant.get("clip").and_then(Value::as_bool) == Some(true),
                ));
            }
        }
        // A nested instance may show another component; its own state must
        // otherwise match, and its children follow its component.
        "INSTANCE" => {
            if default.get("overrides") != variant.get("overrides") {
                return Err(mismatch());
            }
            for item in
                nested_instance_overrides(default, variant, &path, resolve.component, false)?
            {
                push(item.value);
            }
        }
        _ => {
            if opaque_payload(default) != opaque_payload(variant) {
                return Err(mismatch());
            }
            return Ok(());
        }
    }
    let visible = |node: &Value| node.get("visible").and_then(Value::as_bool) != Some(false);
    if visible(default) != visible(variant) {
        push(OverrideValue::Visible(visible(variant)));
    }
    let opacity = |node: &Value| node.get("opacity").and_then(Value::as_f64).unwrap_or(1.0);
    if opacity(default).to_bits() != opacity(variant).to_bits() {
        push(OverrideValue::Opacity(opacity(variant)));
    }
    // An instance's own placement sizes its root.
    if !root {
        for (axis, length, make) in [
            (
                "horizontal",
                "width",
                OverrideValue::Width as fn(SizeIntent) -> OverrideValue,
            ),
            ("vertical", "height", OverrideValue::Height),
        ] {
            let before = sizing(default, axis, length).ok_or_else(mismatch)?;
            let after = sizing(variant, axis, length).ok_or_else(mismatch)?;
            if before != after {
                push(make(after));
            }
        }
        // Positions of freeform children have no override.
        if !in_flow && (default.get("x"), default.get("y")) != (variant.get("x"), variant.get("y"))
        {
            return Err("variants place a layer differently".to_owned());
        }
    }
    if nested {
        return Ok(());
    }
    let stacked = matches!(layout_mode(default), "vertical" | "horizontal");
    for (before, after) in children(default).iter().zip(children(variant)) {
        let flows = stacked && before.get("absolute").and_then(Value::as_bool) != Some(true);
        variant_overrides(before, after, false, flows, resolve, out, faces)?;
    }
    Ok(())
}

/// Named-style references of a variant's layers that differ from the
/// default variant's, by definition layer id (`""` for the root).
fn variant_styles(
    default: &Value,
    variant: &Value,
    id_of: &dyn Fn(&Value) -> Option<EntityId>,
    root: bool,
    out: &mut Map<String, Value>,
) {
    if style_references(default) != style_references(variant) {
        let key = if root {
            String::new()
        } else {
            id_of(default).map(|id| id.to_string()).unwrap_or_default()
        };
        out.insert(key, Value::Object(style_references(variant)));
    }
    if node_type(default) == "INSTANCE" {
        return;
    }
    for (before, after) in children(default).iter().zip(children(variant)) {
        variant_styles(before, after, id_of, false, out);
    }
}

/// A component set this profile maps: enum parameters from variant names,
/// shared boolean and text properties, and variants that correspond to the
/// first (default) variant.
struct SetShape<'a> {
    default: &'a Value,
    parameters: Vec<ComponentParameter>,
    variants: Vec<(BTreeMap<String, String>, &'a Value)>,
}

fn structural_variant(default: &Value, variant: &Value) -> bool {
    node_type(default) != node_type(variant)
        || default.get("slot") != variant.get("slot")
        || (node_type(default) != "INSTANCE"
            && (children(default).len() != children(variant).len()
                || children(default)
                    .iter()
                    .zip(children(variant))
                    .any(|(left, right)| {
                        (node_type(left) != "INSTANCE" && left.get("name") != right.get("name"))
                            || structural_variant(left, right)
                    })))
}

fn complete_variant_tree(root: &Value) -> bool {
    let mut pending = vec![root];
    let mut ids = BTreeSet::new();
    while let Some(node) = pending.pop() {
        if !host_id(node).is_ok_and(|id| ids.insert(id)) {
            return false;
        }
        if matches!(node_type(node), "COMPONENT" | "FRAME" | "SECTION") {
            let children = children(node);
            if node
                .get("childCount")
                .and_then(Value::as_u64)
                .is_some_and(|count| count != children.len() as u64)
            {
                return false;
            }
            pending.extend(children);
        }
    }
    true
}

fn set_shape<'a>(
    node: &'a Value,
    token_of: &dyn Fn(&str) -> Option<EntityId>,
    component_of: &dyn Fn(&str) -> Option<EntityId>,
) -> Result<SetShape<'a>, String> {
    let variants = children(node);
    let default = variants.first().ok_or("the set has no variants")?;
    let mut order: Vec<String> = Vec::new();
    let mut options: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut parsed = Vec::new();
    let shared =
        component_definition(default).ok_or("a variant property type is outside the profile")?;
    for variant in variants {
        if node_type(variant) != "COMPONENT"
            || component_definition(variant).as_ref() != Some(&shared)
        {
            return Err("variants differ in their non-variant properties".to_owned());
        }
        let name = variant.get("name").and_then(Value::as_str).unwrap_or("");
        let values = variant_values(name).ok_or("a variant name is not property=value")?;
        for (property, value) in &values {
            if !order.contains(property) {
                order.push(property.clone());
            }
            let entry = options.entry(property.clone()).or_default();
            if !entry.contains(value) {
                entry.push(value.clone());
            }
        }
        parsed.push((values.into_iter().collect::<BTreeMap<_, _>>(), variant));
    }
    let defaults = &parsed[0].0;
    let mut parameters: Vec<ComponentParameter> = Vec::new();
    for property in &order {
        let default = defaults
            .get(property)
            .ok_or("the default variant does not set every variant property")?;
        if shared
            .parameters
            .iter()
            .any(|parameter| &parameter.name == property)
        {
            return Err("a variant property shares its name with another property".to_owned());
        }
        parameters.push(ComponentParameter {
            name: property.clone(),
            kind: ParameterKind::Enum {
                options: options[property].clone(),
                default: default.clone(),
            },
        });
    }
    parameters.extend(shared.parameters);
    let mut seen = BTreeSet::new();
    for (values, variant) in &parsed {
        if values.len() != order.len() || !seen.insert(values.clone()) {
            return Err("variants repeat or omit a variant property".to_owned());
        }
        if structural_variant(default, variant) {
            if !complete_variant_tree(default) || !complete_variant_tree(variant) {
                return Err(
                    "structural variant snapshots must include each layer exactly once".to_owned(),
                );
            }
            continue;
        }
        variant_overrides(
            default,
            variant,
            true,
            true,
            &Resolvers {
                definition: &|_| Some(EntityId::new(1)),
                token: token_of,
                component: component_of,
            },
            &mut Vec::new(),
            &mut Vec::new(),
        )?;
    }
    Ok(SetShape {
        default,
        parameters,
        variants: parsed.into_iter().skip(1).collect(),
    })
}

fn main_component(node: &Value) -> Option<String> {
    let main = node.get("mainComponent")?;
    main.as_u64()
        .map(|id| id.to_string())
        .or_else(|| main.as_str().map(str::to_owned))
}

fn binding_field(field: &str) -> Option<BindingField> {
    match field {
        "characters" => Some(BindingField::TextContent),
        "visible" => Some(BindingField::Visible),
        "mainComponent" => Some(BindingField::Component),
        "slot" => Some(BindingField::Slot),
        _ => None,
    }
}

const MAIN_ALIGNMENTS: [(&str, MainAlign); 6] = [
    ("min", MainAlign::Start),
    ("center", MainAlign::Center),
    ("max", MainAlign::End),
    ("spaceBetween", MainAlign::SpaceBetween),
    ("spaceAround", MainAlign::SpaceAround),
    ("spaceEvenly", MainAlign::SpaceEvenly),
];

fn figcraft_main_align(node: &Value) -> Option<MainAlign> {
    let key = node
        .pointer("/layout/mainAlign")
        .and_then(Value::as_str)
        .unwrap_or("min");
    MAIN_ALIGNMENTS
        .iter()
        .find_map(|(name, align)| (*name == key).then_some(*align))
}

fn figcraft_wrap(node: &Value) -> Result<Option<StackWrap>, &'static str> {
    match node.pointer("/layout/wrap") {
        None | Some(Value::Bool(false)) => return Ok(None),
        Some(Value::Bool(true)) => {}
        _ => return Err("wrap must be a boolean"),
    }
    let gap = node
        .pointer("/layout/crossGap")
        .map_or_else(|| Some(number(node, "/layout/gap")), Value::as_f64);
    let cross_gap = gap
        .filter(|gap| gap.is_finite() && *gap >= 0.0)
        .ok_or("wrapped line gap must be a finite non-negative number")?;
    let distribute_lines = match node.pointer("/layout/contentAlign") {
        None => false,
        Some(value) if value.as_str() == Some("auto") => false,
        Some(value) if value.as_str() == Some("spaceBetween") => true,
        _ => return Err("unknown wrapped line alignment"),
    };
    Ok(Some(StackWrap {
        cross_gap,
        distribute_lines,
    }))
}

/// Auto layout of a frame or component layer.
fn layout_of(node: &Value) -> LayoutStyle {
    let mut layout = LayoutStyle::default();
    match layout_mode(node) {
        "vertical" => {
            layout.family = LayoutFamily::Stack;
            layout.direction = FlowDirection::Column;
        }
        "horizontal" => {
            layout.family = LayoutFamily::Stack;
            layout.direction = FlowDirection::Row;
        }
        _ => {}
    }
    if layout.family == LayoutFamily::Stack {
        layout.gap = number(node, "/layout/gap");
        layout.stack.main_align = figcraft_main_align(node).unwrap_or_default();
        layout.stack.wrap = figcraft_wrap(node).unwrap_or_default();
        layout.padding = Edges {
            top: number(node, "/layout/padding/0"),
            right: number(node, "/layout/padding/1"),
            bottom: number(node, "/layout/padding/2"),
            left: number(node, "/layout/padding/3"),
        };
        layout.align = match node.pointer("/layout/crossAlign").and_then(Value::as_str) {
            Some("center") => Align::Center,
            Some("max") => Align::End,
            _ => Align::Start,
        };
    }
    layout
}

/// Overrides for the `overrides` groups `FigCraft` reports on one layer of
/// an instance. `path` is empty for the instance root.
fn group_overrides(
    node: &Value,
    path: &[EntityId],
    out: &mut Vec<Override>,
    faces: &mut Vec<FontFaceName>,
) -> Result<(), String> {
    let groups: Vec<&str> = node
        .get("overrides")
        .and_then(Value::as_array)
        .map(|groups| groups.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let is_text = node_type(node) == "TEXT";
    let root = path.is_empty();
    let mut push = |value: OverrideValue| {
        out.push(Override {
            path: path.to_vec(),
            value,
        });
    };
    if groups
        .iter()
        .any(|group| matches!(*group, "resizing" | "size"))
        && ["minWidth", "maxWidth", "minHeight", "maxHeight"]
            .iter()
            .any(|key| node.get(key).is_some_and(|value| !value.is_null()))
    {
        return Err("instance size limits are outside the profile".to_owned());
    }
    let (mut text_done, mut layout_done, mut size_done) = (false, false, false);
    for group in groups {
        match group {
            "characters" | "textStyle" | "fills" if is_text => {
                if !text_done {
                    // Inside an instance the override groups are read here,
                    // not by the plain-text check.
                    let mut layer = node.clone();
                    if let Some(object) = layer.as_object_mut() {
                        object.remove("overrides");
                    }
                    let (text, face) = plain_text(&layer)?;
                    faces.push(face);
                    push(OverrideValue::Text(text));
                    text_done = true;
                }
            }
            "fills" => push(OverrideValue::Fill(fill(node)?)),
            "visible" => push(OverrideValue::Visible(
                node.get("visible").and_then(Value::as_bool) != Some(false),
            )),
            "opacity" => push(OverrideValue::Opacity(
                node.get("opacity").and_then(Value::as_f64).unwrap_or(1.0),
            )),
            "corners" => push(OverrideValue::CornerRadius(corner_radius(node)?)),
            "slot" if node.get("slot").and_then(Value::as_str).is_some() => {}
            "strokes" => push(OverrideValue::Stroke(stroke(node)?)),
            "padding" | "gap" | "alignment" => {
                if !layout_done {
                    push(OverrideValue::Layout(layout_of(node)));
                    layout_done = true;
                }
            }
            "size" | "resizing" if !root => {
                if size_done {
                    continue;
                }
                size_done = true;
                let width = sizing(node, "horizontal", "width").ok_or("width is unknown")?;
                let height = sizing(node, "vertical", "height").ok_or("height is unknown")?;
                push(OverrideValue::Width(width));
                push(OverrideValue::Height(height));
            }
            // The instance's own placement and name are authored on it.
            "size" | "resizing" | "position" | "name" if root => {}
            // A nested instance's component and property values are read
            // from its main component and properties.
            "props" | "component" if node_type(node) == "INSTANCE" && !root => {}
            other => {
                return Err(format!(
                    "instance override group {other} is outside the profile"
                ));
            }
        }
    }
    Ok(())
}

/// Matches an instance's children to its main component's layers by order;
/// `definition_layers` holds the corresponding layers of the definition tree
/// (the default variant of a set).
#[expect(
    clippy::too_many_arguments,
    reason = "the three parallel layer lists and the id maps are all inputs"
)]
fn match_instance_children(
    instance: &[Value],
    main: &[Value],
    definition_layers: &[Value],
    document: &Document,
    ids: &BTreeMap<String, EntityId>,
    token_of: &dyn Fn(&str) -> Option<EntityId>,
    component_of: &dyn Fn(&str) -> Option<EntityId>,
    state: &mut InstanceState,
    faces: &mut Vec<FontFaceName>,
) -> Result<(), String> {
    if instance.len() != main.len() || main.len() != definition_layers.len() {
        return Err("instance children differ from the main component".to_owned());
    }
    for ((child, source), layer) in instance.iter().zip(main).zip(definition_layers) {
        if node_type(child) != node_type(source)
            || style_references(child) != style_references(source)
        {
            return Err("instance children differ from the main component".to_owned());
        }
        let definition = host_id(layer)
            .ok()
            .and_then(|host| ids.get(&host))
            .copied()
            .ok_or("a main-component layer is not in the snapshot")?;
        let has_overrides = child
            .get("overrides")
            .and_then(Value::as_array)
            .is_some_and(|groups| !groups.is_empty());
        let opaque = document
            .entities
            .get(&definition)
            .is_none_or(|entity| matches!(entity.kind, EntityKind::Unknown(_)));
        if opaque {
            if has_overrides
                || child.get("componentProperties") != source.get("componentProperties")
                || child.get("boundVariables") != source.get("boundVariables")
            {
                return Err("overrides of opaque layers are outside the profile".to_owned());
            }
            continue;
        }
        if node_type(child) == "INSTANCE" {
            // Its own placement and visibility groups, then its component
            // and property values; its children follow its component.
            group_overrides(child, &[definition], &mut state.overrides, faces)?;
            state.overrides.extend(nested_instance_overrides(
                source,
                child,
                &[definition],
                component_of,
                true,
            )?);
            continue;
        }
        group_overrides(child, &[definition], &mut state.overrides, faces)?;
        state
            .overrides
            .extend(binding_overrides(source, child, &[definition], token_of)?);
        if child_slot_contents(child, source, document, component_of, state)? {
            continue;
        }
        match_instance_children(
            children(child),
            children(source),
            children(layer),
            document,
            ids,
            token_of,
            component_of,
            state,
            faces,
        )?;
    }
    Ok(())
}

fn slot_item_uses_defaults(
    item: &Value,
    component: &Entity,
    resolve: &dyn Fn(&str) -> Option<EntityId>,
) -> bool {
    let Some(definition) = &component.authored.component else {
        return false;
    };
    let main_name = item.get("mainComponentName").and_then(Value::as_str);
    let enums: BTreeMap<_, _> = definition
        .parameters
        .iter()
        .filter_map(|parameter| {
            if let ParameterKind::Enum { default, .. } = &parameter.kind {
                Some((parameter.name.clone(), default.clone()))
            } else {
                None
            }
        })
        .collect();
    let default_main = if enums.is_empty() {
        main_name == component.name.as_deref()
    } else {
        main_name
            .and_then(variant_values)
            .is_some_and(|values| values.into_iter().collect::<BTreeMap<_, _>>() == enums)
    };
    default_main
        && item.get("componentProperties").is_none_or(|properties| {
            properties.as_object().is_some_and(|properties| {
                properties.iter().all(|(name, value)| {
                    definition
                        .parameters
                        .iter()
                        .find(|parameter| &parameter.name == name)
                        .is_some_and(|parameter| match parameter.kind.default_value() {
                            ParameterValue::Boolean(default) => value.as_bool() == Some(default),
                            ParameterValue::Text(default) | ParameterValue::Enum(default) => {
                                value.as_str() == Some(&default)
                            }
                            ParameterValue::Component(default) => {
                                component_reference(value).and_then(|target| resolve(&target))
                                    == Some(default)
                            }
                            ParameterValue::Slot(_) => false,
                        })
                })
            })
        })
}

fn child_slot_contents(
    child: &Value,
    source: &Value,
    document: &Document,
    resolve: &dyn Fn(&str) -> Option<EntityId>,
    state: &mut InstanceState,
) -> Result<bool, String> {
    let overridden = child
        .get("overrides")
        .and_then(Value::as_array)
        .is_some_and(|groups| groups.iter().any(|group| group == "slot"));
    if !overridden {
        return Ok(false);
    }
    let name = child
        .get("slot")
        .and_then(Value::as_str)
        .filter(|name| source.get("slot").and_then(Value::as_str) == Some(name))
        .ok_or("a slot override has no matching definition frame")?;
    let items = children(child);
    if items.is_empty() || items.len() > nuif_core::MAX_SLOT_COMPONENTS {
        return Err("slot replacements require a complete, non-empty list".to_owned());
    }
    let mut components = Vec::new();
    for item in items {
        let component = main_component(item)
            .and_then(|host| resolve(&host))
            .and_then(|id| document.entities.get(&id))
            .ok_or("a slot item has no mapped component")?;
        if node_type(item) != "INSTANCE"
            || item.get("overrides").is_some()
            || !slot_item_uses_defaults(item, component, resolve)
            || sizing(item, "horizontal", "width") != Some(component.authored.width.clone())
            || sizing(item, "vertical", "height") != Some(component.authored.height.clone())
            || (!matches!(layout_mode(source), "horizontal" | "vertical")
                && (number(item, "/x") != 0.0 || number(item, "/y") != 0.0))
            || components.contains(&component.id)
        {
            return Err("slot items must be distinct, unmodified default instances".to_owned());
        }
        components.push(component.id);
    }
    if state
        .parameters
        .insert(name.to_owned(), ParameterValue::Slot(components))
        .is_some()
    {
        return Err("a slot name is repeated in the instance".to_owned());
    }
    Ok(true)
}

/// Instance state of an `INSTANCE` layer of a mapped component.
#[expect(
    clippy::too_many_arguments,
    reason = "the instance, its main and definition layers and the id maps are all inputs"
)]
fn instance_state(
    node: &Value,
    main: &Value,
    definition_root: &Value,
    definition: &ComponentDefinition,
    document: &Document,
    ids: &BTreeMap<String, EntityId>,
    resolve: &dyn Fn(&str) -> Option<EntityId>,
    token_of: &dyn Fn(&str) -> Option<EntityId>,
    faces: &mut Vec<FontFaceName>,
) -> Result<Option<InstanceState>, String> {
    let mut state = InstanceState::default();
    // Variable bindings follow the main component; rebinding in an instance
    // is outside the profile.
    if style_references(node) != style_references(main) {
        return Err("styles that differ from the main component".to_owned());
    }
    state
        .overrides
        .extend(binding_overrides(main, node, &[], token_of)?);
    // The variant an instance shows sets the enum parameters.
    let enums = definition
        .parameters
        .iter()
        .any(|parameter| matches!(parameter.kind, ParameterKind::Enum { .. }));
    if enums {
        let name = main.get("name").and_then(Value::as_str).unwrap_or("");
        for (property, value) in variant_values(name).ok_or("the main is not a variant")? {
            let parameter = definition
                .parameters
                .iter()
                .find(|parameter| parameter.name == property)
                .ok_or("the variant property is not defined")?;
            let value = ParameterValue::Enum(value);
            if value != parameter.kind.default_value() {
                state.parameters.insert(property, value);
            }
        }
    }
    if let Some(properties) = node.get("componentProperties").and_then(Value::as_object) {
        for (name, value) in properties {
            let parameter = definition
                .parameters
                .iter()
                .find(|parameter| &parameter.name == name)
                .ok_or_else(|| format!("instance property {name} is not defined"))?;
            let value = match (&parameter.kind, value) {
                (ParameterKind::Boolean { .. }, Value::Bool(value)) => {
                    ParameterValue::Boolean(*value)
                }
                (ParameterKind::Text { .. }, Value::String(value)) => {
                    ParameterValue::Text(value.clone())
                }
                (ParameterKind::Component { .. }, value) => ParameterValue::Component(
                    component_reference(value)
                        .and_then(|host| resolve(&host))
                        .ok_or_else(|| {
                            format!("instance property {name} names an unmapped component")
                        })?,
                ),
                _ => return Err(format!("instance property {name} has the wrong type")),
            };
            if value != parameter.kind.default_value() {
                state.parameters.insert(name.clone(), value);
            }
        }
    }
    group_overrides(node, &[], &mut state.overrides, faces)?;
    match_instance_children(
        children(node),
        children(main),
        children(definition_root),
        document,
        ids,
        token_of,
        resolve,
        &mut state,
        faces,
    )?;
    drop_bound_literals(&mut state.overrides);
    nuif_core::sort_overrides(&mut state.overrides);
    Ok((state != InstanceState::default()).then_some(state))
}

fn hex_color(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| {
        u8::from_str_radix(&hex[index..index + 2], 16)
            .ok()
            .map(|byte| f32::from(byte) / 255.0)
    };
    Some(Color {
        space: ColorSpace::Srgb,
        red: channel(0)?,
        green: channel(2)?,
        blue: channel(4)?,
        alpha: if hex.len() == 8 { channel(6)? } else { 1.0 },
    })
}

fn color_hex(color: &Color) -> Option<String> {
    let byte = |component: f32| {
        let scaled = (component * 255.0).round();
        if !(0.0..=255.0).contains(&scaled) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is a rounded integer checked to lie in 0..=255"
        )]
        let byte = scaled as u8;
        ((f32::from(byte) / 255.0).to_bits() == component.to_bits()).then_some(byte)
    };
    let (r, g, b, a) = (
        byte(color.red)?,
        byte(color.green)?,
        byte(color.blue)?,
        byte(color.alpha)?,
    );
    Some(if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    })
}

fn sizing(node: &Value, axis: &str, length: &str) -> Option<SizeIntent> {
    match node
        .pointer(&format!("/sizing/{axis}"))
        .and_then(Value::as_str)
    {
        Some("hug") => Some(SizeIntent::Auto),
        Some("fill") => Some(SizeIntent::Fill),
        Some("fixed") | None => node
            .get(length)
            .and_then(Value::as_f64)
            .map(SizeIntent::Fixed),
        Some(_) => None,
    }
}

fn number(node: &Value, pointer: &str) -> f64 {
    node.pointer(pointer).and_then(Value::as_f64).unwrap_or(0.0)
}

/// Properties outside the profile on a supported layer.
fn unsupported_properties(node: &Value) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    let mut flag = |name: &'static str, present: bool, reason: &str| {
        if present {
            found.push((name, reason.to_owned()));
        }
    };
    flag(
        "rotation",
        node.get("rotation")
            .and_then(Value::as_f64)
            .is_some_and(|value| value.to_bits() != 0.0_f64.to_bits()),
        "rotation is outside profile 0",
    );
    flag(
        "cornerSmoothing",
        node.get("cornerSmoothing")
            .and_then(Value::as_f64)
            .is_some_and(|value| value != 0.0),
        "corner smoothing is outside RFC 0016",
    );
    flag(
        "effects",
        node.get("effects")
            .and_then(Value::as_array)
            .is_some_and(|effects| !effects.is_empty()),
        "effects are outside profile 0",
    );
    flag(
        "blend",
        node.get("blend")
            .and_then(Value::as_str)
            .is_some_and(|blend| blend != "normal" && blend != "passThrough"),
        "blend modes are outside profile 0",
    );
    flag(
        "sectionContentsHidden",
        node.get("sectionContentsHidden").and_then(Value::as_bool) == Some(true),
        "a section whose contents are hidden is a host presentation state",
    );
    for key in ["minWidth", "maxWidth", "minHeight", "maxHeight"] {
        let present = node.get(key).is_some_and(|value| !value.is_null());
        if present {
            found.push(("size limits", format!("{key} is outside profile 0")));
        }
    }
    if matches!(node_type(node), "FRAME" | "COMPONENT") {
        let mode = layout_mode(node);
        if mode == "grid" {
            found.push((
                "layout",
                "grid auto layout is not mapped by this profile".to_owned(),
            ));
        }
        if matches!(mode, "horizontal" | "vertical") {
            if let Err(reason) = figcraft_wrap(node) {
                found.push(("layout", reason.to_owned()));
            }
            let unsupported = [
                (
                    figcraft_main_align(node).is_none(),
                    "unknown main-axis alignment",
                ),
                (
                    node.pointer("/layout/crossAlign")
                        .and_then(Value::as_str)
                        .is_some_and(|align| !matches!(align, "min" | "center" | "max")),
                    "unsupported cross-axis alignment",
                ),
                (
                    node.pointer("/layout/reverseZ").and_then(Value::as_bool) == Some(true),
                    "reverse canvas stacking",
                ),
                (
                    node.get("strokes")
                        .and_then(Value::as_array)
                        .is_some_and(|strokes| !strokes.is_empty())
                        && node.get("strokeAlign").and_then(Value::as_str) == Some("inside")
                        && node
                            .pointer("/layout/strokesIncluded")
                            .and_then(Value::as_bool)
                            == Some(true),
                    "inside stroke included in auto layout",
                ),
            ];
            found.extend(
                unsupported
                    .into_iter()
                    .filter(|(present, _)| *present)
                    .map(|(_, reason)| ("layout", reason.to_owned())),
            );
        }
    }
    found
}

/// Authored content of an opaque layer: the node without its id,
/// `pluginData` and the geometry `FigCraft` resolves from layout (position,
/// absolute bounds, and hug- or fill-sized lengths), recursively.
fn opaque_payload(node: &Value) -> Value {
    let mut payload = node.clone();
    if let Some(object) = payload.as_object_mut() {
        for key in ["id", "pluginData", "x", "y", "absoluteBounds"] {
            object.remove(key);
        }
        for (axis, length) in [("horizontal", "width"), ("vertical", "height")] {
            let fixed = node
                .pointer(&format!("/sizing/{axis}"))
                .and_then(Value::as_str)
                .is_none_or(|sizing| sizing == "fixed");
            if !fixed {
                object.remove(length);
            }
        }
        if let Some(Value::Array(children)) = object.get_mut("children") {
            for child in children.iter_mut() {
                *child = opaque_payload(child);
            }
        }
    }
    payload
}

/// An `Unknown` entity for a layer this profile does not map. Its content
/// stays in `FigCraft`; the payload is a SHA-256 fingerprint of the layer's
/// authored content (`opaque_payload`), which is enough to refuse plans that
/// would change it and keeps large files within the profile-0 budgets.
fn opaque_entity(id: EntityId, kind: &str, node: &Value) -> Result<Entity, AdapterError> {
    use sha2::{Digest as _, Sha256};
    let content = serde_json::to_vec(&opaque_payload(node))
        .map_err(|error| AdapterError::InvalidSnapshot(error.to_string()))?;
    let digest = Sha256::digest(&content);
    let hex = digest.iter().fold(String::new(), |mut hex, byte| {
        use std::fmt::Write as _;
        let _ = write!(hex, "{byte:02x}");
        hex
    });
    let bytes = serde_json::to_vec(&json!({"sha256": hex, "bytes": content.len()}))
        .map_err(|error| AdapterError::InvalidSnapshot(error.to_string()))?;
    Ok(Entity::new(
        id,
        EntityKind::Unknown(UnknownKind {
            namespace: OPAQUE_NAMESPACE.to_owned(),
            kind: kind.to_ascii_lowercase(),
            schema_version: 1,
            payload: OpaquePayload {
                encoding: OpaqueEncoding::Octets,
                bytes,
            },
        }),
    ))
}

fn opaque_fidelity(id: EntityId, pointer: String) -> FidelityEntry {
    FidelityEntry {
        target: CorrespondenceTarget::Entity { id },
        pointer,
        status: Fidelity::Unsupported {
            reason: "kept in FigCraft: NUIF records a fingerprint of the layer and plans never change it"
                .to_owned(),
        },
    }
}

/// Keys a plain text layer may carry; any other key keeps it opaque.
const TEXT_KEYS: &[&str] = &[
    "id",
    "name",
    "type",
    "characters",
    "fontFamily",
    "fontStyle",
    "fontWeight",
    "wordBreak",
    "fontSize",
    "lineHeight",
    "letterSpacing",
    "textAlign",
    "textAutoResize",
    "fills",
    "width",
    "height",
    "x",
    "y",
    "sizing",
    "constraints",
    "absoluteBounds",
    "pluginData",
    "visible",
    "opacity",
    "absolute",
    "overrides",
    "boundVariables",
    "propertyReferences",
    "variableModes",
    "styles",
    "textStyleRanges",
];

/// Extension namespace of the named styles a layer uses.
pub const STYLES_NAMESPACE: &str = "org.figcraft.styles";

/// Non-empty named-style references of a layer (`styles` entries that are
/// not null).
fn style_references(node: &Value) -> Map<String, Value> {
    node.get("styles")
        .and_then(Value::as_object)
        .map(|styles| {
            styles
                .iter()
                .filter(|(_, style)| !style.is_null())
                .map(|(kind, style)| (kind.clone(), style.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// `node.set` keys a named style governs: writing them would detach it.
fn styled_keys(kind: &str) -> &'static [&'static str] {
    match kind {
        "text" => &[
            "fontFamily",
            "fontStyle",
            "fontSize",
            "lineHeight",
            "letterSpacing",
        ],
        "fill" => &["fills"],
        "stroke" => &["strokes", "strokeSides"],
        _ => &[],
    }
}

/// Stable id of the linked font asset for one face.
#[must_use]
pub fn face_asset_id(face: &FontFaceName) -> AssetId {
    let key = format!("{}\0{}", face.family, face.style.as_deref().unwrap_or(""));
    AssetId::new(derived_id("font-face", &key).0)
}

fn number_or_text(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|number: &f64| number.is_finite())
}

/// Text properties assumed to have their defaults when absent. Snapshots
/// with explicit non-default settings remain opaque.
pub const UNOBSERVED_TEXT_PROPERTIES: &str =
    "vertical alignment, letter case, paragraph spacing and indent, and OpenType features";

fn percent(text: &str) -> Option<f64> {
    text.strip_suffix('%')
        .and_then(|number| number.trim().parse::<f64>().ok())
        .filter(|number| number.is_finite())
}

/// In an unvaried face, `FigCraft` derives the reported weight from the style.
/// A font axis is a distinct setting, so `fontVariations` stays outside `TEXT_KEYS`.
fn style_weight(name: &str) -> u16 {
    let name = name.to_ascii_lowercase().replace([' ', '-'], "");
    let digits = name
        .split(|c: char| !c.is_ascii_digit())
        .next()
        .unwrap_or_default();
    if let Ok(number @ 1..=1000) = digits.parse() {
        return number;
    }
    for (weight, descriptors) in [
        (100, &["thin", "hairline"][..]),
        (200, &["extralight", "ultralight"]),
        (300, &["light"]),
        (500, &["medium"]),
        (600, &["semibold", "demibold"]),
        (800, &["extrabold", "ultrabold"]),
        (900, &["black"]),
        (700, &["bold"]),
        (900, &["heavy"]),
    ] {
        if descriptors.iter().any(|word| name.contains(word)) {
            return weight;
        }
    }
    400
}

/// Maps a plain single-style text layer (RFC 0017) or explains why not.
#[expect(
    clippy::too_many_lines,
    reason = "one key-by-key mapping keeps every refusal next to the key it concerns"
)]
fn plain_text(node: &Value) -> Result<(TextContent, FontFaceName), String> {
    let object = node.as_object().ok_or("text layer is not an object")?;
    if let Some(key) = object.keys().find(|key| !TEXT_KEYS.contains(&key.as_str())) {
        return Err(format!("text key {key} is outside the profile"));
    }
    // FigCraft records an edited text as `overrides: ["characters"]` so that
    // instance swaps keep it; that bookkeeping is ignored and never written.
    if let Some(overrides) = object.get("overrides")
        && !overrides
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item == "characters"))
    {
        return Err("text overrides other than characters are outside the profile".to_owned());
    }
    let family = object
        .get("fontFamily")
        .and_then(Value::as_str)
        .ok_or("font family is missing")?;
    let name = object
        .get("fontStyle")
        .and_then(Value::as_str)
        .ok_or("font style is missing")?;
    if object
        .get("fontWeight")
        .is_some_and(|weight| weight != style_weight(name))
    {
        return Err("font weight disagrees with the linked face".to_owned());
    }
    if object.get("wordBreak").is_some_and(|mode| mode != "normal") {
        return Err("non-default word breaking is outside the profile".to_owned());
    }
    let face = FontFaceName {
        family: family.to_owned(),
        style: Some(name.to_owned()),
        weight: None,
        slant: None,
        postscript_name: None,
        version: None,
    };
    let size = object
        .get("fontSize")
        .and_then(number_or_text)
        .filter(|size| *size > 0.0)
        .ok_or("font size is missing")?;
    // FigCraft centres the line box (half-leading) and rounds line pitches to
    // whole pixels.
    let mut style = TextStyle {
        line_height_snap: LineHeightSnap::WholePixel,
        leading: LeadingModel::HalfLeading,
        ..TextStyle::default()
    };
    let line_height = match object.get("lineHeight") {
        None => {
            style.line_height_rule = Some(LineHeightRule::FontMetrics);
            None
        }
        Some(Value::String(text)) if text.eq_ignore_ascii_case("auto") => {
            style.line_height_rule = Some(LineHeightRule::FontMetrics);
            None
        }
        Some(Value::String(text)) if text.ends_with('%') => {
            let value = percent(text)
                .filter(|value| *value > 0.0)
                .ok_or("line height is malformed")?;
            style.line_height_rule = Some(LineHeightRule::Percent(value));
            None
        }
        Some(value) => Some(
            number_or_text(value)
                .filter(|value| *value > 0.0)
                .ok_or("line height is malformed")?,
        ),
    };
    style.letter_spacing = match object.get("letterSpacing") {
        None => TextLength::default(),
        Some(Value::String(text)) if text.ends_with('%') => {
            let value = percent(text).ok_or("letter spacing is malformed")?;
            if value == 0.0 {
                TextLength::default()
            } else {
                TextLength::Percent(value)
            }
        }
        Some(value) => {
            let value = number_or_text(value).ok_or("letter spacing is malformed")?;
            TextLength::Px(if value == 0.0 { 0.0 } else { value })
        }
    };
    style.align = match object
        .get("textAlign")
        .and_then(Value::as_str)
        .unwrap_or("left")
    {
        "left" => TextAlign::Left,
        "center" => TextAlign::Center,
        "right" => TextAlign::Right,
        other => return Err(format!("text alignment {other} is outside the profile")),
    };
    match object
        .get("textAutoResize")
        .and_then(Value::as_str)
        .unwrap_or("widthAndHeight")
    {
        "widthAndHeight" => {}
        "height" => style.wrap = TextWrap::Word,
        "none" => {
            style.wrap = TextWrap::Word;
            style.overflow = TextOverflow::Visible;
        }
        other => return Err(format!("text auto-resize {other} is outside the profile")),
    }
    // `node.get` omits `fills` when a text has none: its glyphs are invisible.
    style.color = match fill(node)? {
        None => Some(transparent()),
        Some(color) if color == nuif_core::black() => None,
        Some(color) => Some(color),
    };
    let content = object
        .get("characters")
        .and_then(Value::as_str)
        .ok_or("characters are missing")?;
    // One named text style over the whole text, or none: several ranges are
    // rich text.
    if let Some(ranges) = object.get("textStyleRanges") {
        let style = node.pointer("/styles/text");
        let length = content.encode_utf16().count();
        let single = ranges
            .as_array()
            .is_some_and(|ranges| match ranges.as_slice() {
                [] => true,
                [range] => {
                    range.get(0).and_then(Value::as_u64) == Some(0)
                        && range
                            .get(1)
                            .and_then(Value::as_u64)
                            .is_some_and(|end| usize::try_from(end).ok() == Some(length))
                        && range.get(2).is_some_and(|id| Some(id) == style)
                }
                _ => false,
            });
        if !single {
            return Err("text with several style ranges is outside the profile".to_owned());
        }
    }
    Ok((
        TextContent {
            content: content.to_owned(),
            font: family.to_owned(),
            font_sha256: None,
            font_asset: Some(face_asset_id(&face)),
            size,
            line_height,
            style,
        },
        face,
    ))
}

const fn transparent() -> Color {
    Color {
        space: ColorSpace::Srgb,
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 0.0,
    }
}

/// `node.set` keys for a text entity, or why it has no `FigCraft` form.
fn text_params(
    document: &Document,
    entity: &Entity,
    params: &mut Map<String, Value>,
    pointer: &str,
) -> Result<(), AdapterError> {
    let unsupported = |what: &str| {
        AdapterError::UnsupportedDocument(format!("{pointer}: {what} in {NODES_PROFILE_NAME}"))
    };
    let text = entity
        .authored
        .text
        .as_ref()
        .ok_or_else(|| unsupported("a text without content has no FigCraft form"))?;
    let face = match text
        .font_asset
        .and_then(|asset| document.assets.get(&asset))
    {
        Some(Asset {
            kind: AssetKind::Font(FontAsset {
                face: Some(face), ..
            }),
            ..
        }) if text.font_sha256.is_none() => face,
        _ => return Err(unsupported("text must request a linked face")),
    };
    let style_name = face
        .style
        .as_deref()
        .ok_or_else(|| unsupported("a face without a style name has no FigCraft form"))?;
    let style = &text.style;
    if style.leading != LeadingModel::HalfLeading
        || style.line_height_snap != LineHeightSnap::WholePixel
    {
        return Err(unsupported(
            "text must use half-leading and whole-pixel line pitches",
        ));
    }
    if style.vertical_align != TextVerticalAlign::Top {
        return Err(unsupported("only top vertical text alignment is supported"));
    }
    let line_height = match (text.line_height, style.line_height_rule) {
        (Some(value), None) => json!(value),
        (None, Some(LineHeightRule::Percent(value))) => json!(format!("{value}%")),
        (None, Some(LineHeightRule::FontMetrics)) => json!("auto"),
        _ => return Err(unsupported("an ambiguous line height has no FigCraft form")),
    };
    let letter_spacing = match style.letter_spacing {
        TextLength::Px(value) => json!(value),
        TextLength::Percent(value) => json!(format!("{value}%")),
    };
    let align = match style.align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
        TextAlign::Start | TextAlign::End => {
            return Err(unsupported(
                "logical text alignment has no FigCraft form; use left, center or right",
            ));
        }
    };
    let auto_resize = match (style.wrap, style.overflow) {
        (TextWrap::None, TextOverflow::Clip) => "widthAndHeight",
        (TextWrap::Word, TextOverflow::Clip) => "height",
        (TextWrap::Word, TextOverflow::Visible) => "none",
        (TextWrap::None, TextOverflow::Visible) => {
            return Err(unsupported("unwrapped text with visible overflow"));
        }
    };
    let width_hugs = entity.authored.width == SizeIntent::Auto;
    let height_hugs = entity.authored.height == SizeIntent::Auto;
    let consistent = match auto_resize {
        "widthAndHeight" => width_hugs && height_hugs,
        "height" => !width_hugs && height_hugs,
        _ => !width_hugs && !height_hugs,
    };
    if !consistent {
        return Err(unsupported(
            "text sizing must match its wrap and overflow (auto-resize)",
        ));
    }
    let fills = match style.color {
        None => json!(["#000000"]),
        Some(color) if color == transparent() => json!([]),
        Some(color) => json!([color_hex(&color).ok_or_else(|| {
            AdapterError::UnrepresentableValue {
                pointer: format!("{pointer}/authored/text/style/color"),
            }
        })?]),
    };
    params.insert("characters".to_owned(), json!(text.content));
    params.insert("fontFamily".to_owned(), json!(face.family));
    params.insert("fontStyle".to_owned(), json!(style_name));
    params.insert("fontSize".to_owned(), json!(text.size));
    params.insert("lineHeight".to_owned(), line_height);
    params.insert("letterSpacing".to_owned(), letter_spacing);
    params.insert("textAlign".to_owned(), json!(align));
    params.insert("textAutoResize".to_owned(), json!(auto_resize));
    params.insert("fills".to_owned(), fills);
    Ok(())
}

fn face_asset(face: &FontFaceName) -> Asset {
    Asset {
        schema_version: 1,
        id: face_asset_id(face),
        name: Some(face.to_string()),
        resource: None,
        portability: AssetPortability::Linked,
        kind: AssetKind::Font(FontAsset {
            face_index: 0,
            decoder_profile: String::new(),
            names: Vec::new(),
            axes: std::collections::BTreeMap::new(),
            features: std::collections::BTreeMap::new(),
            coverage: Vec::new(),
            policy_evidence: std::collections::BTreeMap::new(),
            face: Some(face.clone()),
        }),
    }
}

fn corner_radius(node: &Value) -> Result<CornerRadii, String> {
    match node.get("cornerRadius") {
        None | Some(Value::Null) => Ok(CornerRadii::default()),
        Some(Value::Number(radius)) => radius
            .as_f64()
            .map(CornerRadii::uniform)
            .ok_or_else(|| "corner radius is malformed".to_owned()),
        Some(Value::Array(radii)) => {
            match radii.iter().map(Value::as_f64).collect::<Option<Vec<_>>>() {
                Some(values) if values.len() == 4 => Ok(CornerRadii {
                    top_left: values[0],
                    top_right: values[1],
                    bottom_right: values[2],
                    bottom_left: values[3],
                }),
                _ => Err("corner radii must be four numbers".to_owned()),
            }
        }
        Some(_) => Err("corner radius is malformed".to_owned()),
    }
}

fn stroke(node: &Value) -> Result<Option<Stroke>, String> {
    let strokes = node.get("strokes").and_then(Value::as_array);
    let Some(strokes) = strokes.filter(|strokes| !strokes.is_empty()) else {
        return Ok(None);
    };
    for key in [
        "strokeTopWeight",
        "strokeRightWeight",
        "strokeBottomWeight",
        "strokeLeftWeight",
        "dashes",
        "widthProfile",
        "brush",
    ] {
        if node
            .get(key)
            .is_some_and(|value| !value.is_null() && value != &json!([]))
        {
            return Err(format!("{key} is outside RFC 0016"));
        }
    }
    let [paint] = strokes.as_slice() else {
        return Err("multiple strokes are outside RFC 0016".to_owned());
    };
    let object = paint.as_object().ok_or("stroke is not an object")?;
    if object.get("type").and_then(Value::as_str) != Some("solid")
        || object.keys().any(|key| key != "type" && key != "color")
    {
        return Err("only one plain solid stroke is in RFC 0016".to_owned());
    }
    let color = object
        .get("color")
        .and_then(Value::as_str)
        .and_then(hex_color)
        .ok_or("stroke colour is malformed")?;
    let width = node
        .get("strokeWeight")
        .and_then(Value::as_f64)
        .ok_or("stroke weight is missing")?;
    let align = match node.get("strokeAlign").and_then(Value::as_str) {
        Some("inside") => StrokeAlign::Inside,
        Some("center") => StrokeAlign::Center,
        Some("outside") => StrokeAlign::Outside,
        _ => return Err("stroke alignment is missing or unknown".to_owned()),
    };
    let sides = match node.get("strokeSides") {
        None | Some(Value::Null) => None,
        Some(Value::Array(values)) => match values.as_slice() {
            [top, right, bottom, left] => {
                let number = |value: &Value| {
                    value
                        .as_f64()
                        .filter(|width| *width >= 0.0)
                        .ok_or("per-side stroke widths must be non-negative numbers")
                };
                Some(Edges {
                    top: number(top)?,
                    right: number(right)?,
                    bottom: number(bottom)?,
                    left: number(left)?,
                })
            }
            _ => return Err("per-side stroke widths must have four values".to_owned()),
        },
        _ => return Err("per-side stroke widths must be an array".to_owned()),
    };
    if sides.is_some() && node_type(node) == "ELLIPSE" {
        return Err("per-side stroke widths require a box".to_owned());
    }
    Ok(Some(Stroke {
        color,
        width,
        align,
        sides,
    }))
}

fn fill(node: &Value) -> Result<Option<Color>, String> {
    let Some(fills) = node.get("fills").and_then(Value::as_array) else {
        return Ok(None);
    };
    match fills.as_slice() {
        [] => Ok(None),
        [paint] => {
            let object = paint.as_object().ok_or("fill is not an object")?;
            if object.get("type").and_then(Value::as_str) != Some("solid")
                || object.keys().any(|key| key != "type" && key != "color")
            {
                return Err("only one plain solid fill is in profile 0".to_owned());
            }
            object
                .get("color")
                .and_then(Value::as_str)
                .and_then(hex_color)
                .map(Some)
                .ok_or_else(|| "fill colour is malformed".to_owned())
        }
        _ => Err("multiple fills are outside profile 0".to_owned()),
    }
}

/// Imports a node snapshot as a profile-0 document.
///
/// # Errors
///
/// Rejects snapshots outside the bounded profile and documents that fail
/// validation.
pub fn import_nodes(
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
) -> Result<ImportedNodes, AdapterError> {
    import_nodes_with(snapshot, correspondence, None)
}

/// The variables a layer snapshot's bindings refer to: the document of a
/// `variable.list` import (its tokens and collections) and its
/// correspondence.
#[derive(Clone, Debug, PartialEq)]
pub struct VariablesContext {
    pub tokens: Document,
    pub correspondence: crate::VariablesCorrespondence,
}

/// What a layer import may draw on besides the snapshot.
#[derive(Clone, Copy, Debug, Default)]
pub struct NodeContext<'a> {
    /// Component bindings, instance sources and explicit variable modes from
    /// the saved file.
    pub supplement: Option<&'a SavedSupplement>,
    /// Variables for `boundVariables` (RFC 0019 token bindings).
    pub variables: Option<&'a VariablesContext>,
}

/// Extension namespace of variable bindings the profile does not map.
pub const BINDINGS_NAMESPACE: &str = "org.figcraft.bindings";

/// [`import_nodes`] with component bindings and instance sources from a
/// saved file. Explicit snapshot and saved bindings must agree.
///
/// # Errors
///
/// As [`import_nodes`].
pub fn import_nodes_with(
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    supplement: Option<&SavedSupplement>,
) -> Result<ImportedNodes, AdapterError> {
    import_nodes_in(
        snapshot,
        correspondence,
        NodeContext {
            supplement,
            variables: None,
        },
    )
}

/// [`import_nodes`] with a saved-file supplement and variables: bound
/// properties become token bindings (RFC 0019) and explicit variable modes
/// become mode selections.
///
/// # Errors
///
/// As [`import_nodes`].
pub fn import_nodes_in(
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    context: NodeContext<'_>,
) -> Result<ImportedNodes, AdapterError> {
    // A component or instance whose overrides validation rejects (for
    // example an override of a layer that stayed opaque) is kept opaque, and
    // the import is repeated; each round keeps at least one more layer
    // opaque, so it ends.
    let mut opaque = BTreeSet::new();
    loop {
        match import_attempt(snapshot, correspondence, context, &opaque)? {
            Ok(imported) => return Ok(imported),
            Err(rejected) => {
                let before = opaque.len();
                opaque.extend(rejected);
                if opaque.len() == before {
                    return Err(AdapterError::InvalidDocument(
                        "component overrides do not validate".to_owned(),
                    ));
                }
            }
        }
    }
}

/// `FigCraft` 0.20 includes these maps on the layers themselves. A partial
/// snapshot may omit either map. Two different observations of the same
/// map cannot describe one revision of the design.
fn layer_metadata(
    layers: &[Walked<'_>],
    saved: Option<&SavedSupplement>,
) -> Result<SavedSupplement, AdapterError> {
    let mut metadata = SavedSupplement::default();
    for layer in layers {
        for (key, table, prior) in [
            (
                "propertyReferences",
                &mut metadata.bindings,
                saved.and_then(|data| data.bindings.get(&layer.id)),
            ),
            (
                "variableModes",
                &mut metadata.modes,
                saved.and_then(|data| data.modes.get(&layer.id)),
            ),
        ] {
            let fields = if let Some(raw) = layer.node.get(key) {
                let observed: BTreeMap<String, String> = serde_json::from_value(raw.clone())
                    .map_err(|_| {
                        AdapterError::InvalidSnapshot(format!(
                            "layer {} has invalid {key}",
                            layer.id
                        ))
                    })?;
                if prior.is_some_and(|fields| fields != &observed) {
                    return Err(AdapterError::InvalidSnapshot(format!(
                        "layer {} {key} disagrees with the saved file",
                        layer.id
                    )));
                }
                observed
            } else if let Some(prior) = prior {
                prior.clone()
            } else {
                continue;
            };
            if !fields.is_empty() {
                table.insert(layer.id.clone(), fields);
            }
        }
    }
    Ok(metadata)
}

/// One import with `opaque` components and instances kept opaque; the inner
/// `Err` names further layers whose component state validation rejected.
#[expect(
    clippy::too_many_lines,
    reason = "identity repair and property mapping stay together so each fidelity outcome is auditable"
)]
fn import_attempt(
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    context: NodeContext<'_>,
    opaque: &BTreeSet<String>,
) -> Result<Result<ImportedNodes, BTreeSet<String>>, AdapterError> {
    let supplement = context.supplement;
    let completed = complete_snapshot(snapshot);
    let snapshot = &completed;
    let variable_token = |variable: &str| {
        context.variables.and_then(|variables| {
            variables
                .correspondence
                .variables
                .get(variable)
                .copied()
                .filter(|token| variables.tokens.tokens.contains_key(token))
        })
    };
    let components: BTreeSet<String> = mappable_components(&snapshot.roots, &variable_token)
        .into_iter()
        .filter(|id| !opaque.contains(id))
        .collect();
    let mut walked = Vec::new();
    for root in &snapshot.roots {
        walk(root, None, &components, &mut walked)?;
    }
    let mut seen_hosts = BTreeSet::new();
    for item in &walked {
        if !seen_hosts.insert(item.id.clone()) {
            return Err(AdapterError::InvalidSnapshot(format!(
                "duplicate layer id {}",
                item.id
            )));
        }
    }

    // Identity: recorded correspondence, else pluginData, else derived. A
    // pluginData id held by several layers stays with the recorded or
    // lowest-numbered layer; the others are repaired.
    let claimed: BTreeMap<String, Option<EntityId>> = walked
        .iter()
        .map(|item| {
            let plugin = item
                .node
                .pointer(&format!("/pluginData/{}", NUIF_ID_KEY.replace('/', "~1")))
                .and_then(Value::as_str)
                .and_then(|text| text.parse::<EntityId>().ok());
            (item.id.clone(), plugin)
        })
        .collect();
    let numeric = |id: &str| id.parse::<u64>().unwrap_or(u64::MAX);
    let mut owner: BTreeMap<EntityId, String> = BTreeMap::new();
    for (host, entity) in &correspondence.nodes {
        if claimed.contains_key(host) {
            owner.insert(*entity, host.clone());
        }
    }
    let mut ordered: Vec<&Walked<'_>> = walked.iter().collect();
    ordered.sort_by_key(|item| numeric(&item.id));
    for item in &ordered {
        if let Some(Some(entity)) = claimed.get(&item.id) {
            owner.entry(*entity).or_insert_with(|| item.id.clone());
        }
    }
    let mut mapping = NodeCorrespondence {
        document: Some(correspondence.document.unwrap_or_else(|| {
            derived_id(
                "node-document",
                walked.first().map_or("figcraft", |item| item.id.as_str()),
            )
        })),
        nodes: BTreeMap::new(),
    };
    let mut repaired = Vec::new();
    let mut ids: BTreeMap<String, EntityId> = BTreeMap::new();
    for item in &walked {
        let plugin = claimed[&item.id];
        let entity = match plugin {
            Some(entity) if owner.get(&entity) == Some(&item.id) => entity,
            _ => {
                let entity = correspondence
                    .nodes
                    .get(&item.id)
                    .copied()
                    .filter(|entity| owner.get(entity).is_none_or(|holder| *holder == item.id))
                    .unwrap_or_else(|| derived_id("node", &item.id));
                repaired.push(item.id.clone());
                entity
            }
        };
        ids.insert(item.id.clone(), entity);
        mapping.nodes.insert(item.id.clone(), entity);
    }

    // Every layer in the snapshot, and the set that owns each variant of a
    // mapped set.
    let mut all_nodes: BTreeMap<String, &Value> = BTreeMap::new();
    let mut stack: Vec<&Value> = snapshot.roots.iter().collect();
    while let Some(node) = stack.pop() {
        if all_nodes.len() > MAX_NODES * 4 {
            return Err(AdapterError::InvalidSnapshot(format!(
                "more than {} layers",
                MAX_NODES * 4
            )));
        }
        if let Ok(id) = host_id(node) {
            all_nodes.insert(id, node);
        }
        stack.extend(children(node));
    }
    let mut variant_owner: BTreeMap<String, String> = BTreeMap::new();
    for item in &walked {
        if node_type(item.node) == "COMPONENT_SET" && components.contains(&item.id) {
            for variant in children(item.node) {
                if let Ok(variant) = host_id(variant) {
                    variant_owner.insert(variant, item.id.clone());
                }
            }
        }
    }
    // A component reference (instance swap) as an entity id: a component,
    // or the set that owns a variant.
    let resolve_component = |host: &str| -> Option<EntityId> {
        let owner = variant_owner.get(host).map_or(host, String::as_str);
        components
            .contains(owner)
            .then(|| ids.get(owner).copied())
            .flatten()
    };
    let Some(document_id) = mapping.document else {
        return Err(AdapterError::PlanMismatch);
    };
    let mut document = Document::empty(document_id);
    let mut fidelity = Vec::new();
    let mut correspondences = Vec::new();
    for item in &walked {
        let id = ids[&item.id];
        // A mapped set takes its properties from its default variant and its
        // name and position from the set.
        let placement = item.node;
        let set_default = (node_type(placement) == "COMPONENT_SET"
            && components.contains(&item.id))
        .then(|| children(placement).first())
        .flatten();
        let node = set_default.unwrap_or(placement);
        let kind = node_type(node);
        let pointer = |property: &str| format!("/host/nodes/{}/{property}", item.id);
        let text = (kind == "TEXT").then(|| plain_text(node).ok()).flatten();
        let main = (kind == "INSTANCE")
            .then(|| main_component(node))
            .flatten()
            .and_then(|main| {
                if components.contains(&main) {
                    Some(main)
                } else {
                    variant_owner.get(&main).cloned()
                }
            })
            .filter(|main| ids.contains_key(main));
        let mapped = match kind {
            "COMPONENT" => item.alternate_root || components.contains(&item.id),
            "INSTANCE" => main.is_some() && !opaque.contains(&item.id),
            _ => supported_type(kind) || text.is_some(),
        };
        let mut entity = if mapped {
            let entity_kind = match kind {
                // A section is a freeform canvas container.
                "FRAME" | "SECTION" => EntityKind::Container,
                "COMPONENT" if item.alternate_root => EntityKind::Container,
                "COMPONENT" => EntityKind::Component,
                "INSTANCE" => EntityKind::Instance {
                    component: main.as_ref().map_or(id, |main| ids[main]),
                },
                "RECTANGLE" => EntityKind::Shape(ShapeKind::Rectangle),
                "TEXT" => EntityKind::Text,
                _ => EntityKind::Shape(ShapeKind::Ellipse),
            };
            let mut entity = Entity::new(id, entity_kind);
            if kind == "COMPONENT" && !item.alternate_root {
                entity.authored.component = component_definition_with(node, &resolve_component);
            }
            entity
        } else {
            fidelity.push(opaque_fidelity(id, pointer("type")));
            opaque_entity(id, kind, node)?
        };
        entity.name = placement
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if mapped {
            let width = sizing(node, "horizontal", "width");
            let height = sizing(node, "vertical", "height");
            match (width, height) {
                (Some(width), Some(height)) => {
                    entity.authored.width = width;
                    entity.authored.height = height;
                }
                _ => {
                    return Err(AdapterError::InvalidSnapshot(format!(
                        "layer {} has unknown sizing",
                        item.id
                    )));
                }
            }
            if !item.in_flow {
                if item.parent.is_some()
                    && node.get("absolute").and_then(Value::as_bool) == Some(true)
                {
                    fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id },
                        pointer: pointer("absolute"),
                        status: Fidelity::Unsupported {
                            reason: "absolute children of auto layout are outside profile 0"
                                .to_owned(),
                        },
                    });
                }
                entity.authored.position = Point {
                    x: number(placement, "/x"),
                    y: number(placement, "/y"),
                };
            }
            if kind == "INSTANCE" {
                // Appearance comes from the component and root overrides;
                // the state is read once every layer has its id.
                for (property, reason) in unsupported_properties(node) {
                    fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id },
                        pointer: pointer(property),
                        status: Fidelity::Unsupported { reason },
                    });
                }
                for property in ["name", "size", "position"] {
                    fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id },
                        pointer: pointer(property),
                        status: Fidelity::Lossless,
                    });
                }
                correspondences.push(HostCorrespondenceRecord {
                    target: CorrespondenceTarget::Entity { id },
                    host_object_id: item.id.clone(),
                    host_property: None,
                });
                if item.parent.is_none() {
                    document.roots.push(id);
                }
                document.entities.insert(id, entity);
                continue;
            }
            if kind == "FRAME"
                && let Some(slot) = node.get("slot").and_then(Value::as_str)
            {
                entity
                    .authored
                    .bindings
                    .insert(BindingField::Slot, slot.to_owned());
            }
            if matches!(kind, "FRAME" | "COMPONENT" | "SECTION") {
                entity.authored.layout = layout_of(node);
            }
            if kind != "TEXT" {
                match fill(node) {
                    Ok(color) => entity.authored.fill = color,
                    Err(reason) => fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id },
                        pointer: pointer("fills"),
                        status: Fidelity::Unsupported { reason },
                    }),
                }
            }
            let mut visual = nuif_core::VisualProperties {
                visible: node.get("visible").and_then(Value::as_bool) != Some(false),
                clip_content: node.get("clip").and_then(Value::as_bool) == Some(true),
                ..nuif_core::VisualProperties::default()
            };
            if let Some(opacity) = node.get("opacity").and_then(Value::as_f64) {
                visual.opacity = opacity;
            }
            match corner_radius(node) {
                Ok(radii) if radii.is_zero() || kind != "ELLIPSE" => visual.corner_radius = radii,
                Ok(_) => fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("cornerRadius"),
                    status: Fidelity::Unsupported {
                        reason: "corner radii on ellipses are outside RFC 0016".to_owned(),
                    },
                }),
                Err(reason) => fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("cornerRadius"),
                    status: Fidelity::Unsupported { reason },
                }),
            }
            match stroke(node) {
                Ok(value) => visual.stroke = value,
                Err(reason) => fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("strokes"),
                    status: Fidelity::Unsupported { reason },
                }),
            }
            if let Some((content, face)) = text {
                entity.authored.text = Some(content);
                let asset = face_asset(&face);
                document.assets.entry(asset.id).or_insert(asset);
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("text"),
                    status: Fidelity::Approximated {
                        reason: format!(
                            "the snapshot omits {UNOBSERVED_TEXT_PROPERTIES}. The adapter assumes their defaults and never writes them"
                        ),
                    },
                });
            }
            // Right-angle rotations of freeform layers convert exactly.
            let rotation = node.get("rotation").and_then(Value::as_f64).unwrap_or(0.0);
            let turned = (rotation != 0.0 && !item.in_flow && kind != "TEXT")
                .then(|| quarter_turns(nuif_rotation(rotation)))
                .flatten()
                .zip(node.get("width").and_then(Value::as_f64))
                .zip(node.get("height").and_then(Value::as_f64));
            if let Some(((turns, width), height)) = turned {
                let (x, y) = unrotated_position(
                    (number(placement, "/x"), number(placement, "/y")),
                    (width, height),
                    turns,
                );
                entity.authored.position = Point { x, y };
                visual.rotation = nuif_rotation(rotation);
            }
            entity.authored.visual = visual.into();
            for (property, reason) in unsupported_properties(node) {
                if property == "rotation" && turned.is_some() {
                    continue;
                }
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer(property),
                    status: Fidelity::Unsupported { reason },
                });
            }
            for property in ["name", "size", "position", "layout", "fills", "visual"] {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer(property),
                    status: Fidelity::Lossless,
                });
            }
            entity.children = children(node)
                .iter()
                .map(|child| host_id(child).map(|child| ids[&child]))
                .collect::<Result<_, _>>()?;
        }
        correspondences.push(HostCorrespondenceRecord {
            target: CorrespondenceTarget::Entity { id },
            host_object_id: item.id.clone(),
            host_property: None,
        });
        if item.parent.is_none() {
            document.roots.push(id);
        }
        document.entities.insert(id, entity);
    }
    let host_pointer = |host: &str, property: &str| format!("/host/nodes/{host}/{property}");
    // Component bindings (RFC 0018).
    let metadata = layer_metadata(&walked, supplement)?;
    let mut observed_bindings = BTreeSet::new();
    let parents: BTreeMap<&str, &str> = walked
        .iter()
        .filter_map(|item| Some((item.id.as_str(), item.parent.as_deref()?)))
        .collect();
    for (host, fields) in &metadata.bindings {
        let Some(&entity_id) = ids.get(host) else {
            continue;
        };
        let mut ancestor = parents.get(host.as_str()).copied();
        let mut definition = None;
        while let Some(candidate) = ancestor {
            if let Some(entity) = ids.get(candidate).and_then(|id| document.entities.get(id))
                && entity.kind == EntityKind::Component
            {
                observed_bindings.extend(fields.values().map(|name| (entity.id, name.clone())));
                definition.clone_from(&entity.authored.component);
                break;
            }
            ancestor = parents.get(candidate).copied();
        }
        let Some(entity) = document.entities.get_mut(&entity_id) else {
            continue;
        };
        for (field, name) in fields {
            let parameter = definition.as_ref().and_then(|definition| {
                definition
                    .parameters
                    .iter()
                    .find(|parameter| &parameter.name == name)
            });
            let bound = binding_field(field).filter(|field| {
                parameter.is_some_and(|parameter| match field {
                    BindingField::Visible => {
                        matches!(parameter.kind, ParameterKind::Boolean { .. })
                    }
                    BindingField::TextContent => {
                        matches!(parameter.kind, ParameterKind::Text { .. })
                            && entity.authored.text.is_some()
                    }
                    BindingField::Component => {
                        matches!(parameter.kind, ParameterKind::Component { .. })
                            && matches!(entity.kind, EntityKind::Instance { .. })
                    }
                    BindingField::Slot => {
                        matches!(parameter.kind, ParameterKind::Slot { .. })
                            && entity.authored.bindings.get(&BindingField::Slot) == Some(name)
                    }
                })
            });
            if let Some(bound) = bound {
                entity.authored.bindings.insert(bound, name.clone());
            } else {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id: entity_id },
                    pointer: host_pointer(host, "bindings"),
                    status: Fidelity::Unsupported {
                        reason: format!("binding of {field} to {name} is outside the profile"),
                    },
                });
            }
        }
    }
    // Set definitions (RFC 0018 variants), now that every layer has its id.
    for item in &walked {
        if node_type(item.node) != "COMPONENT_SET" || !components.contains(&item.id) {
            continue;
        }
        let shape = set_shape(item.node, &variable_token, &resolve_component)
            .map_err(AdapterError::InvalidSnapshot)?;
        let id_of = |layer: &Value| host_id(layer).ok().and_then(|host| ids.get(&host).copied());
        let mut faces = Vec::new();
        let mut variants = Vec::new();
        let mut variant_style_records = Vec::new();
        for (values, variant) in &shape.variants {
            if structural_variant(shape.default, variant) {
                variants.push(ComponentVariant {
                    values: values.clone(),
                    overrides: Vec::new(),
                    alternate_tree: Some(id_of(variant).ok_or(AdapterError::PlanMismatch)?),
                });
                continue;
            }
            let mut overrides = Vec::new();
            variant_overrides(
                shape.default,
                variant,
                true,
                true,
                &Resolvers {
                    definition: &id_of,
                    token: &variable_token,
                    component: &resolve_component,
                },
                &mut overrides,
                &mut faces,
            )
            .map_err(AdapterError::InvalidSnapshot)?;
            let mut styles = Map::new();
            variant_styles(shape.default, variant, &id_of, true, &mut styles);
            if !styles.is_empty() {
                variant_style_records.push(json!({"values": values, "layers": styles}));
            }
            drop_bound_literals(&mut overrides);
            nuif_core::sort_overrides(&mut overrides);
            variants.push(ComponentVariant {
                values: values.clone(),
                overrides,
                alternate_tree: None,
            });
        }
        for face in faces {
            let asset = face_asset(&face);
            document.assets.entry(asset.id).or_insert(asset);
        }
        let id = ids[&item.id];
        let shared =
            component_definition_with(shape.default, &resolve_component).ok_or_else(|| {
                AdapterError::InvalidSnapshot("a set property is unresolvable".to_owned())
            })?;
        let parameters = shape
            .parameters
            .into_iter()
            .filter(|parameter| matches!(parameter.kind, ParameterKind::Enum { .. }))
            .chain(shared.parameters)
            .collect();
        if let Some(entity) = document.entities.get_mut(&id) {
            entity
                .children
                .extend(variants.iter().filter_map(|variant| variant.alternate_tree));
            entity.authored.component = Some(ComponentDefinition {
                parameters,
                variants,
            });
            if !variant_style_records.is_empty() {
                // Merged with the default variant's own references, if any.
                let mut styles: Map<String, Value> = entity
                    .extensions
                    .0
                    .get(STYLES_NAMESPACE)
                    .and_then(|payload| serde_json::from_slice(&payload.bytes).ok())
                    .unwrap_or_default();
                styles.insert("variants".to_owned(), Value::Array(variant_style_records));
                let bytes = serde_json::to_vec(&styles)
                    .map_err(|error| AdapterError::InvalidSnapshot(error.to_string()))?;
                entity.extensions.0.insert(
                    STYLES_NAMESPACE.to_owned(),
                    OpaquePayload {
                        encoding: OpaqueEncoding::Octets,
                        bytes,
                    },
                );
                document
                    .extension_declarations
                    .used
                    .insert(STYLES_NAMESPACE.to_owned());
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: host_pointer(&item.id, "styles"),
                    status: Fidelity::PreservedUnrenderable {
                        namespace: STYLES_NAMESPACE.to_owned(),
                    },
                });
            }
        }
        fidelity.push(FidelityEntry {
            target: CorrespondenceTarget::Entity { id },
            pointer: host_pointer(&item.id, "children"),
            status: Fidelity::Unsupported {
                reason: "the component set's own frame and variant arrangement are not imported"
                    .to_owned(),
            },
        });
    }
    // Instance state, now that every layer has its id.
    for item in &walked {
        let id = ids[&item.id];
        let Some(EntityKind::Instance { component }) =
            document.entities.get(&id).map(|entity| entity.kind.clone())
        else {
            continue;
        };
        let main_id = main_component(item.node);
        let main = main_id
            .as_ref()
            .and_then(|main| all_nodes.get(main.as_str()).copied());
        let definition_root = main_id
            .as_ref()
            .filter(|main| !ids.contains_key(main.as_str()))
            .and_then(|main| variant_owner.get(main))
            .and_then(|set| all_nodes.get(set.as_str()))
            .and_then(|set| children(set).first())
            .or(main);
        let definition = document
            .entities
            .get(&component)
            .and_then(|entity| entity.authored.component.clone());
        let mut faces = Vec::new();
        let state = match (main, definition_root, definition) {
            (Some(main), Some(root), Some(definition)) => instance_state(
                item.node,
                main,
                root,
                &definition,
                &document,
                &ids,
                &resolve_component,
                &variable_token,
                &mut faces,
            ),
            _ => Err("the main component is not mapped".to_owned()),
        };
        if let Ok(state) = state {
            for face in faces {
                let asset = face_asset(&face);
                document.assets.entry(asset.id).or_insert(asset);
            }
            if let Some(entity) = document.entities.get_mut(&id) {
                entity.authored.instance = state;
            }
            fidelity.push(FidelityEntry {
                target: CorrespondenceTarget::Entity { id },
                pointer: host_pointer(&item.id, "componentProperties"),
                status: Fidelity::Lossless,
            });
        } else {
            let mut opaque = opaque_entity(id, "INSTANCE", item.node)?;
            opaque.name = item
                .node
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            document.entities.insert(id, opaque);
            fidelity.retain(|entry| entry.target != CorrespondenceTarget::Entity { id });
            fidelity.push(opaque_fidelity(id, host_pointer(&item.id, "type")));
        }
    }
    if supplement.is_none() {
        for item in &walked {
            let id = ids[&item.id];
            if document.entities.get(&id).is_some_and(|entity| {
                entity
                    .authored
                    .component
                    .as_ref()
                    .is_some_and(|definition| {
                        definition.parameters.iter().any(|parameter| {
                            !observed_bindings.contains(&(id, parameter.name.clone()))
                        })
                    })
            }) {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: host_pointer(&item.id, "componentPropertyDefinitions"),
                    status: Fidelity::Approximated {
                        reason: "the snapshot has no property references for one or more parameters. Pass the saved file to verify missing bindings".to_owned(),
                    },
                });
            }
        }
    }
    // Named styles stay in FigCraft; their references are kept as an
    // extension, and plans never write the properties they govern.
    for item in &walked {
        let id = ids[&item.id];
        let source = if node_type(item.node) == "COMPONENT_SET" {
            children(item.node).first().unwrap_or(item.node)
        } else {
            item.node
        };
        let styles = style_references(source);
        let Some(entity) = document.entities.get_mut(&id) else {
            continue;
        };
        if styles.is_empty()
            || matches!(
                entity.kind,
                EntityKind::Unknown(_) | EntityKind::Instance { .. }
            )
        {
            continue;
        }
        // A set's variant styles are already recorded; keep them.
        let mut merged: Map<String, Value> = entity
            .extensions
            .0
            .get(STYLES_NAMESPACE)
            .and_then(|payload| serde_json::from_slice(&payload.bytes).ok())
            .unwrap_or_default();
        let recorded = !merged.is_empty();
        merged.extend(styles);
        let bytes = serde_json::to_vec(&merged)
            .map_err(|error| AdapterError::InvalidSnapshot(error.to_string()))?;
        entity.extensions.0.insert(
            STYLES_NAMESPACE.to_owned(),
            OpaquePayload {
                encoding: OpaqueEncoding::Octets,
                bytes,
            },
        );
        document
            .extension_declarations
            .used
            .insert(STYLES_NAMESPACE.to_owned());
        if !recorded {
            fidelity.push(FidelityEntry {
                target: CorrespondenceTarget::Entity { id },
                pointer: host_pointer(&item.id, "styles"),
                status: Fidelity::PreservedUnrenderable {
                    namespace: STYLES_NAMESPACE.to_owned(),
                },
            });
        }
    }
    // Variables (RFC 0019): tokens, explicit modes and bound properties.
    let mut unmapped: BTreeMap<EntityId, (String, Map<String, Value>)> = BTreeMap::new();
    if let Some(variables) = context.variables {
        document.tokens.clone_from(&variables.tokens.tokens);
        document
            .token_collections
            .clone_from(&variables.tokens.token_collections);
        for (host, modes) in &metadata.modes {
            let Some(&entity) = ids.get(host) else {
                continue;
            };
            for (collection, mode) in modes {
                match (
                    variables.correspondence.collections.get(collection),
                    variables.correspondence.modes.get(mode),
                ) {
                    (Some(collection), Some(mode)) => {
                        document
                            .token_mode_selections
                            .entry(entity)
                            .or_default()
                            .insert(*collection, *mode);
                    }
                    _ => fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id: entity },
                        pointer: host_pointer(host, "variableModes"),
                        status: Fidelity::Unsupported {
                            reason: "a variable mode of an unmapped collection".to_owned(),
                        },
                    }),
                }
            }
        }
    } else {
        for host in metadata.modes.keys() {
            fidelity.push(FidelityEntry {
                target: CorrespondenceTarget::Entity { id: ids[host] },
                pointer: host_pointer(host, "variableModes"),
                status: Fidelity::Unsupported {
                    reason: "explicit modes need the matching variable collections".to_owned(),
                },
            });
        }
    }
    for item in &walked {
        let id = ids[&item.id];
        let source = if node_type(item.node) == "COMPONENT_SET" {
            children(item.node).first().unwrap_or(item.node)
        } else {
            item.node
        };
        let Some(bound) = source.get("boundVariables").and_then(Value::as_object) else {
            continue;
        };
        let Some(entity) = document.entities.get_mut(&id) else {
            continue;
        };
        if matches!(
            entity.kind,
            EntityKind::Unknown(_) | EntityKind::Instance { .. }
        ) {
            continue;
        }
        let is_text = entity.kind == EntityKind::Text;
        for (field, variable) in bound {
            let token = variable
                .as_str()
                .and_then(|variable| {
                    context
                        .variables
                        .and_then(|variables| variables.correspondence.variables.get(variable))
                })
                .filter(|token| document.tokens.contains_key(token));
            let properties = bound_properties_of(field, is_text);
            match token {
                Some(token) if !properties.is_empty() => {
                    for property in properties {
                        entity.authored.token_bindings.insert(*property, *token);
                    }
                }
                _ => {
                    unmapped
                        .entry(id)
                        .or_insert_with(|| (item.id.clone(), Map::new()))
                        .1
                        .insert(field.clone(), variable.clone());
                }
            }
        }
    }
    // A binding whose host value differs from its token's value in the
    // layer's modes (for example through a mode NUIF cannot see) is kept as
    // an extension instead.
    for (id, property) in nuif_core::stale_token_bindings(&document) {
        let Some(entity) = document.entities.get_mut(&id) else {
            continue;
        };
        let Some(token) = entity.authored.token_bindings.remove(&property) else {
            continue;
        };
        let variable = context
            .variables
            .and_then(|variables| {
                variables
                    .correspondence
                    .variables
                    .iter()
                    .find(|(_, candidate)| **candidate == token)
                    .map(|(variable, _)| variable.clone())
            })
            .unwrap_or_default();
        let host = ids
            .iter()
            .find(|(_, candidate)| **candidate == id)
            .map(|(host, _)| host.clone())
            .unwrap_or_default();
        fidelity.push(FidelityEntry {
            target: CorrespondenceTarget::Entity { id },
            pointer: host_pointer(&host, &format!("boundVariables/{}", bind_field(property))),
            status: Fidelity::Approximated {
                reason: "the layer's value differs from its variable's value in the layer's modes; the binding is kept as an extension".to_owned(),
            },
        });
        unmapped
            .entry(id)
            .or_insert_with(|| (host, Map::new()))
            .1
            .insert(bind_field(property).to_owned(), json!(variable));
    }
    for (id, (host, fields)) in unmapped {
        let bytes = serde_json::to_vec(&fields)
            .map_err(|error| AdapterError::InvalidSnapshot(error.to_string()))?;
        if let Some(entity) = document.entities.get_mut(&id) {
            entity.extensions.0.insert(
                BINDINGS_NAMESPACE.to_owned(),
                OpaquePayload {
                    encoding: OpaqueEncoding::Octets,
                    bytes,
                },
            );
        }
        document
            .extension_declarations
            .used
            .insert(BINDINGS_NAMESPACE.to_owned());
        fidelity.push(FidelityEntry {
            target: CorrespondenceTarget::Entity { id },
            pointer: host_pointer(&host, "boundVariables"),
            status: Fidelity::PreservedUnrenderable {
                namespace: BINDINGS_NAMESPACE.to_owned(),
            },
        });
    }
    if document
        .entities
        .values()
        .any(|entity| matches!(entity.kind, EntityKind::Unknown(_)))
    {
        document
            .extension_declarations
            .used
            .insert(OPAQUE_NAMESPACE.to_owned());
    }
    document.normalize_schema_version();
    let diagnostics: Vec<nuif_core::Diagnostic> = validate(&document)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .collect();
    if !diagnostics.is_empty() {
        let host_of: BTreeMap<EntityId, &String> =
            ids.iter().map(|(host, entity)| (*entity, host)).collect();
        let rejected: BTreeSet<String> = diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.code.starts_with("COMPONENT_")
                    || diagnostic.code.starts_with("INSTANCE_")
                    || diagnostic.message.starts_with("materialized:")
            })
            .filter_map(|diagnostic| diagnostic.entity)
            .filter_map(|entity| host_of.get(&entity).map(|host| (*host).clone()))
            .filter(|host| !opaque.contains(host))
            .collect();
        if !rejected.is_empty() {
            return Ok(Err(rejected));
        }
        let codes: Vec<String> = diagnostics
            .into_iter()
            .map(|diagnostic| diagnostic.code)
            .collect();
        return Err(AdapterError::InvalidDocument(codes.join(",")));
    }
    // Self-check: NUIF's expansion of each instance against the host's
    // materialized children.
    if let Ok(expansion) = nuif_core::expand_instances(&document) {
        for item in &walked {
            let id = ids[&item.id];
            let Some(expanded) = expansion.document.entities.get(&id) else {
                continue;
            };
            if !matches!(expanded.kind, EntityKind::Instance { .. })
                || document
                    .entities
                    .get(&id)
                    .is_none_or(|entity| !matches!(entity.kind, EntityKind::Instance { .. }))
            {
                continue;
            }
            let mut mismatches = Vec::new();
            compare_materialized(
                children(item.node),
                &expanded.children,
                &expansion.document,
                &mut mismatches,
            );
            if !mismatches.is_empty() {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: host_pointer(&item.id, "children"),
                    status: Fidelity::Approximated {
                        reason: format!(
                            "the host's materialized {} differ from the NUIF expansion",
                            mismatches.join(", ")
                        ),
                    },
                });
            }
        }
    }
    let mut report = host_report(&document, HostDirection::Import, fidelity, correspondences)?;
    NODES_PROFILE_NAME.clone_into(&mut report.profile);
    Ok(Ok(ImportedNodes {
        document,
        correspondence: mapping,
        repaired,
        report,
    }))
}

/// Names of host instance children whose text or visibility differ from the
/// materialized entities.
fn compare_materialized(
    host: &[Value],
    materialized: &[EntityId],
    expanded: &Document,
    mismatches: &mut Vec<String>,
) {
    for (child, id) in host.iter().zip(materialized) {
        let Some(entity) = expanded.entities.get(id) else {
            continue;
        };
        let name = child.get("name").and_then(Value::as_str).unwrap_or("layer");
        if let (Some(characters), Some(text)) = (
            child.get("characters").and_then(Value::as_str),
            entity.authored.text.as_ref(),
        ) && characters != text.content
        {
            mismatches.push(format!("{name} text"));
        }
        let visible = child.get("visible").and_then(Value::as_bool) != Some(false);
        if visible != entity.authored.visual.visible {
            mismatches.push(format!("{name} visibility"));
        }
        if node_type(child) != "INSTANCE" {
            compare_materialized(children(child), &entity.children, expanded, mismatches);
        }
    }
}

/// Quarter turns of a right-angle rotation in degrees, if it is one.
fn quarter_turns(degrees: f64) -> Option<i64> {
    let turns = degrees / 90.0;
    if !turns.is_finite() || turns.fract() != 0.0 || turns.abs() > 1e6 {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the value is a whole number of quarter turns within a small range"
    )]
    let whole = turns as i64;
    Some(whole.rem_euclid(4))
}

/// `(x, y)` turned clockwise in y-down space by `turns` quarter turns, exactly.
fn turn(turns: i64, (x, y): (f64, f64)) -> (f64, f64) {
    match turns {
        1 => (-y, x),
        2 => (-x, -y),
        3 => (y, -x),
        _ => (x, y),
    }
}

/// `FigCraft` rotation (degrees, counter-clockwise, about the box centre)
/// to NUIF rotation (clockwise in y-down space, in `(-180, 180]`).
fn nuif_rotation(figcraft: f64) -> f64 {
    let degrees = -figcraft;
    if degrees <= -180.0 {
        degrees + 360.0
    } else {
        degrees
    }
}

/// The unrotated box position of a layer whose rotated origin `FigCraft`
/// reports, for a right-angle rotation.
fn unrotated_position(origin: (f64, f64), size: (f64, f64), turns: i64) -> (f64, f64) {
    let (half_width, half_height) = (size.0 / 2.0, size.1 / 2.0);
    let (dx, dy) = turn(turns, (half_width, half_height));
    (origin.0 + dx - half_width, origin.1 + dy - half_height)
}

/// Token-bound properties (RFC 0019) a `FigCraft` `boundVariables` field
/// sets.
fn bound_properties_of(field: &str, text: bool) -> &'static [nuif_core::BoundProperty] {
    use nuif_core::BoundProperty as Bound;
    match field {
        "fill" if text => &[Bound::TextColor],
        "fill" => &[Bound::Fill],
        "stroke" => &[Bound::StrokeColor],
        "strokeWeight" => &[Bound::StrokeWidth],
        "cornerRadius" => &[Bound::CornerRadius],
        "visible" => &[Bound::Visible],
        "gap" => &[Bound::Gap],
        "paddingHorizontal" => &[Bound::PaddingLeft, Bound::PaddingRight],
        "paddingVertical" => &[Bound::PaddingTop, Bound::PaddingBottom],
        "paddingTop" => &[Bound::PaddingTop],
        "paddingRight" => &[Bound::PaddingRight],
        "paddingBottom" => &[Bound::PaddingBottom],
        "paddingLeft" => &[Bound::PaddingLeft],
        "width" => &[Bound::Width],
        "height" => &[Bound::Height],
        "fontSize" if text => &[Bound::FontSize],
        "lineHeight" if text => &[Bound::LineHeight],
        "letterSpacing" if text => &[Bound::LetterSpacing],
        "characters" if text => &[Bound::TextContent],
        // FigCraft opacity variables are percentages; NUIF opacity is 0..1.
        _ => &[],
    }
}

/// The `variable.bind` field of one bound property.
const fn bind_field(property: nuif_core::BoundProperty) -> &'static str {
    use nuif_core::BoundProperty as Bound;
    match property {
        Bound::Fill | Bound::TextColor => "fill",
        Bound::StrokeColor => "stroke",
        Bound::StrokeWidth => "strokeWeight",
        Bound::CornerRadius => "cornerRadius",
        Bound::Opacity => "opacity",
        Bound::Visible => "visible",
        Bound::Gap => "gap",
        Bound::PaddingTop => "paddingTop",
        Bound::PaddingRight => "paddingRight",
        Bound::PaddingBottom => "paddingBottom",
        Bound::PaddingLeft => "paddingLeft",
        Bound::Width => "width",
        Bound::Height => "height",
        Bound::FontSize => "fontSize",
        Bound::LineHeight => "lineHeight",
        Bound::LetterSpacing => "letterSpacing",
        Bound::TextContent => "characters",
    }
}

/// `FigCraft` override groups that hold a bound property.
const fn binding_groups(property: nuif_core::BoundProperty) -> &'static [&'static str] {
    use nuif_core::BoundProperty as Bound;
    match property {
        Bound::Fill | Bound::TextColor => &["fills"],
        Bound::StrokeColor | Bound::StrokeWidth => &["strokes"],
        Bound::CornerRadius => &["corners"],
        Bound::Opacity => &["opacity"],
        Bound::Visible => &["visible"],
        Bound::Gap => &["gap"],
        Bound::PaddingTop | Bound::PaddingRight | Bound::PaddingBottom | Bound::PaddingLeft => {
            &["padding"]
        }
        Bound::Width | Bound::Height => &["size"],
        Bound::FontSize | Bound::LineHeight | Bound::LetterSpacing => &["textStyle"],
        Bound::TextContent => &["characters"],
    }
}

/// Token-bound properties carried by one `node.set` key.
fn bound_by_key(key: &str, text: bool) -> &'static [nuif_core::BoundProperty] {
    use nuif_core::BoundProperty as Bound;
    match key {
        "fills" if text => &[Bound::TextColor],
        "fills" => &[Bound::Fill],
        "strokes" | "strokeWeight" | "strokeAlign" | "strokeSides" => {
            &[Bound::StrokeColor, Bound::StrokeWidth]
        }
        "cornerRadius" => &[Bound::CornerRadius],
        "opacity" => &[Bound::Opacity],
        "visible" => &[Bound::Visible],
        "gap" => &[Bound::Gap],
        "padding" => &[
            Bound::PaddingTop,
            Bound::PaddingRight,
            Bound::PaddingBottom,
            Bound::PaddingLeft,
        ],
        "width" | "sizingH" => &[Bound::Width],
        "height" | "sizingV" => &[Bound::Height],
        "fontSize" => &[Bound::FontSize],
        "lineHeight" => &[Bound::LineHeight],
        "letterSpacing" => &[Bound::LetterSpacing],
        "characters" => &[Bound::TextContent],
        _ => &[],
    }
}

/// `variable.bind` steps that turn `present` bindings into `wanted`, binding
/// `rewritten` properties again; paired paddings bound to one variable use
/// `paddingHorizontal` and `paddingVertical`.
fn bind_steps(
    target: &Value,
    wanted: &BTreeMap<nuif_core::BoundProperty, EntityId>,
    present: &BTreeMap<nuif_core::BoundProperty, EntityId>,
    rewritten: &BTreeSet<nuif_core::BoundProperty>,
    variable_of: &BTreeMap<EntityId, String>,
    pointer: &str,
) -> Result<Vec<CommandStep>, AdapterError> {
    use nuif_core::BoundProperty as Bound;
    let mut binds: BTreeMap<Bound, Option<&str>> = BTreeMap::new();
    for (property, token) in wanted {
        if present.get(property) != Some(token) || rewritten.contains(property) {
            let variable = variable_of.get(token).ok_or_else(|| {
                AdapterError::UnsupportedDocument(format!(
                    "{pointer}: token {token} has no FigCraft variable"
                ))
            })?;
            binds.insert(*property, Some(variable.as_str()));
        }
    }
    for property in present.keys() {
        if !wanted.contains_key(property) {
            binds.insert(*property, None);
        }
    }
    let mut steps = Vec::new();
    let mut push = |field: &str, variable: Option<&str>| {
        steps.push(CommandStep {
            command: "variable.bind".to_owned(),
            params: json!({"ids": [target], "field": field, "variable": variable}),
            name: None,
        });
    };
    for (first, second, field) in [
        (Bound::PaddingLeft, Bound::PaddingRight, "paddingHorizontal"),
        (Bound::PaddingTop, Bound::PaddingBottom, "paddingVertical"),
    ] {
        if let (Some(left), Some(right)) = (binds.get(&first), binds.get(&second))
            && left == right
        {
            push(field, *left);
            binds.remove(&first);
            binds.remove(&second);
        }
    }
    for (property, variable) in binds {
        push(bind_field(property), variable);
    }
    Ok(steps)
}

/// `boundVariables` after `variable.bind` sets or clears one field; a
/// per-side padding splits a paired binding.
fn rebind(node: &mut Value, field: &str, variable: &Value) {
    let Some(object) = node.as_object_mut() else {
        return;
    };
    let bound = object.entry("boundVariables").or_insert_with(|| json!({}));
    let Some(bound) = bound.as_object_mut() else {
        return;
    };
    let pairs = [
        ("paddingHorizontal", "paddingLeft", "paddingRight"),
        ("paddingVertical", "paddingTop", "paddingBottom"),
    ];
    for (pair, first, second) in pairs {
        if field == pair {
            bound.remove(first);
            bound.remove(second);
        } else if (field == first || field == second)
            && let Some(shared) = bound.remove(pair)
        {
            bound.insert(first.to_owned(), shared.clone());
            bound.insert(second.to_owned(), shared);
        }
    }
    if variable.is_null() {
        bound.remove(field);
    } else {
        bound.insert(field.to_owned(), variable.clone());
    }
    if bound.is_empty() {
        object.remove("boundVariables");
    }
}

/// Kinds that hug their content: frames, components and instances.
const fn is_frame_like(kind: &EntityKind) -> bool {
    matches!(
        kind,
        EntityKind::Container | EntityKind::Component | EntityKind::Instance { .. }
    )
}

/// Whether `parent` is inside (or is) a component definition.
fn inside_component(document: &Document, parent: Option<EntityId>) -> bool {
    let mut current = parent;
    let mut steps = 0;
    while let Some(id) = current {
        steps += 1;
        if steps > MAX_NODES {
            return false;
        }
        if document
            .entities
            .get(&id)
            .is_some_and(|entity| entity.kind == EntityKind::Component)
        {
            return true;
        }
        current = document.parent_of(id);
    }
    false
}

/// `instance.setProperties` values that give an instance the effective
/// parameter values of `wanted` under the planned definition. An existing
/// instance keeps the values it showed when a default changes (as
/// `component.editProperty` leaves it), a new property starts at its default,
/// and a `created` instance starts at the planned defaults.
fn instance_properties(
    document: &Document,
    current: &Document,
    component: EntityId,
    wanted: &InstanceState,
    present: &InstanceState,
    created: bool,
    references: &BTreeMap<EntityId, Value>,
) -> Result<Map<String, Value>, AdapterError> {
    let definition = document
        .entities
        .get(&component)
        .and_then(|entity| entity.authored.component.as_ref())
        .ok_or(AdapterError::PlanMismatch)?;
    let old = current
        .entities
        .get(&component)
        .and_then(|entity| entity.authored.component.as_ref());
    let mut properties = Map::new();
    for parameter in &definition.parameters {
        let name = &parameter.name;
        let default = parameter.kind.default_value();
        let after = wanted
            .parameters
            .get(name)
            .cloned()
            .unwrap_or_else(|| default.clone());
        let shown_default = if created {
            None
        } else {
            old.and_then(|old| {
                old.parameters
                    .iter()
                    .find(|previous| {
                        &previous.name == name
                            && std::mem::discriminant(&previous.kind)
                                == std::mem::discriminant(&parameter.kind)
                    })
                    .map(|previous| previous.kind.default_value())
            })
        };
        let before = present
            .parameters
            .get(name)
            .cloned()
            .or(shown_default)
            .unwrap_or(default);
        if before == after {
            continue;
        }
        let value = match after {
            ParameterValue::Slot(_) => continue,
            ParameterValue::Boolean(value) => json!(value),
            ParameterValue::Text(value) | ParameterValue::Enum(value) => json!(value),
            ParameterValue::Component(target) => {
                references.get(&target).cloned().ok_or_else(|| {
                    AdapterError::UnsupportedDocument(format!(
                        "component parameter {name} names a component that is not in the host"
                    ))
                })?
            }
        };
        properties.insert(name.clone(), value);
    }
    Ok(properties)
}

fn slot_steps(
    instance: &Value,
    wanted: &InstanceState,
    present: &InstanceState,
    references: &BTreeMap<EntityId, Value>,
    variant_changed: bool,
) -> Result<Vec<CommandStep>, AdapterError> {
    let mut steps = Vec::new();
    let names: BTreeSet<_> = wanted
        .parameters
        .iter()
        .chain(&present.parameters)
        .filter(|(_, value)| matches!(value, ParameterValue::Slot(_)))
        .map(|(name, _)| name)
        .collect();
    for name in names {
        let before = present.parameters.get(name);
        let after = wanted.parameters.get(name);
        if before == after && !variant_changed {
            continue;
        }
        if let Some(ParameterValue::Slot(components)) = after {
            for (index, component) in components.iter().enumerate() {
                let target = references.get(component).ok_or_else(|| {
                    AdapterError::UnsupportedDocument(format!(
                        "slot {name} selects a component absent from FigCraft"
                    ))
                })?;
                steps.push(CommandStep {
                    command: "instance.slotInsert".to_owned(),
                    params: json!({"id": instance, "slot": name, "component": target, "index": index, "replace": index == 0}),
                    name: None,
                });
            }
        } else {
            steps.push(CommandStep {
                command: "instance.resetSlot".to_owned(),
                params: json!({"id": instance, "slot": name}),
                name: None,
            });
        }
    }
    Ok(steps)
}

fn switches_variant(before: &InstanceState, after: &InstanceState) -> bool {
    before
        .parameters
        .iter()
        .chain(&after.parameters)
        .filter(|(_, value)| matches!(value, ParameterValue::Enum(_)))
        .any(|(name, _)| before.parameters.get(name) != after.parameters.get(name))
}

/// Host value of a parameter default.
fn default_json(
    kind: &ParameterKind,
    references: &BTreeMap<EntityId, Value>,
) -> Result<(&'static str, Value), AdapterError> {
    Ok(match kind {
        ParameterKind::Boolean { default } => ("boolean", json!(default)),
        ParameterKind::Text { default } => ("text", json!(default)),
        ParameterKind::Component { default } => (
            "instanceSwap",
            references.get(default).cloned().ok_or_else(|| {
                AdapterError::UnsupportedDocument(
                    "an instance-swap default names a component that is not in the host".to_owned(),
                )
            })?,
        ),
        ParameterKind::Enum { .. } | ParameterKind::Slot { .. } => {
            return Err(AdapterError::UnsupportedDocument(
                "variant and slot declarations are read-only".to_owned(),
            ));
        }
    })
}

/// `component.addProperty`, `deleteProperty` and `editProperty` steps that
/// turn one definition into another; variants are read-only.
fn protect_structural_definitions(
    current: &Document,
    desired: &Document,
) -> Result<BTreeSet<EntityId>, AdapterError> {
    let mut protected = BTreeSet::new();
    for entity in current.entities.values().filter(|entity| {
        entity
            .authored
            .component
            .as_ref()
            .is_some_and(|definition| definition.alternate_trees().next().is_some())
    }) {
        let mut pending = vec![entity.id];
        while let Some(id) = pending.pop() {
            if !protected.insert(id) {
                continue;
            }
            let existing = &current.entities[&id];
            if desired.entities.get(&id) != Some(existing)
                || current.parent_of(id) != desired.parent_of(id)
            {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "/entities/{id}: definition edits on a structurally varied set are outside {NODES_PROFILE_NAME}"
                )));
            }
            pending.extend(existing.children.iter().copied());
        }
    }
    Ok(protected)
}

fn definition_steps(
    before: &ComponentDefinition,
    after: &ComponentDefinition,
    host: &Value,
    references: &BTreeMap<EntityId, Value>,
    pointer: &str,
) -> Result<Vec<CommandStep>, AdapterError> {
    let unsupported = |what: &str| {
        AdapterError::UnsupportedDocument(format!("{pointer}: {what} in {NODES_PROFILE_NAME}"))
    };
    let enums = |definition: &ComponentDefinition| -> Vec<ComponentParameter> {
        definition
            .parameters
            .iter()
            .filter(|parameter| {
                matches!(
                    parameter.kind,
                    ParameterKind::Enum { .. } | ParameterKind::Slot { .. }
                )
            })
            .cloned()
            .collect()
    };
    if enums(before) != enums(after) || before.variants != after.variants {
        return Err(unsupported("variant and slot declarations are read-only"));
    }
    let others = |definition: &ComponentDefinition| -> Vec<ComponentParameter> {
        definition
            .parameters
            .iter()
            .filter(|parameter| {
                !matches!(
                    parameter.kind,
                    ParameterKind::Enum { .. } | ParameterKind::Slot { .. }
                )
            })
            .cloned()
            .collect()
    };
    let (old, new) = (others(before), others(after));
    if !new.windows(2).all(|pair| pair[0].name < pair[1].name) {
        return Err(unsupported(
            "FigCraft orders boolean, text and instance-swap properties by name",
        ));
    }
    let mut steps = Vec::new();
    for parameter in &old {
        let kept = new
            .iter()
            .find(|candidate| candidate.name == parameter.name);
        let same_kind = kept.is_some_and(|candidate| {
            std::mem::discriminant(&candidate.kind) == std::mem::discriminant(&parameter.kind)
        });
        if !same_kind {
            steps.push(CommandStep {
                command: "component.deleteProperty".to_owned(),
                params: json!({"id": host, "name": parameter.name}),
                name: None,
            });
        }
    }
    for parameter in &new {
        let previous = old
            .iter()
            .find(|candidate| candidate.name == parameter.name);
        let (kind, default) = default_json(&parameter.kind, references)?;
        match previous {
            Some(previous)
                if std::mem::discriminant(&previous.kind)
                    == std::mem::discriminant(&parameter.kind) =>
            {
                if previous.kind != parameter.kind {
                    steps.push(CommandStep {
                        command: "component.editProperty".to_owned(),
                        params: json!({"id": host, "name": parameter.name, "default": default}),
                        name: None,
                    });
                }
            }
            _ => steps.push(CommandStep {
                command: "component.addProperty".to_owned(),
                params: json!({"id": host, "name": parameter.name, "type": kind, "default": default}),
                name: None,
            }),
        }
    }
    Ok(steps)
}

fn shows_default(entity: &Entity, field: BindingField, default: &ParameterValue) -> bool {
    match (field, default) {
        (BindingField::Visible, ParameterValue::Boolean(value)) => {
            entity.authored.visual.visible == *value
        }
        (BindingField::TextContent, ParameterValue::Text(value)) => entity
            .authored
            .text
            .as_ref()
            .is_some_and(|text| &text.content == value),
        (BindingField::Component, ParameterValue::Component(value)) => {
            matches!(entity.kind, EntityKind::Instance { component } if component == *value)
        }
        _ => false,
    }
}

/// Editing a property default also updates each bound layer on the main
/// component, even if a later command unbinds that layer. Check the original
/// bindings before emitting the definition edit.
fn check_bound_defaults(
    current: &Document,
    target: &Document,
    component: &Entity,
    before: &ComponentDefinition,
    after: &ComponentDefinition,
) -> Result<(), AdapterError> {
    let changes: BTreeMap<_, _> = after
        .parameters
        .iter()
        .filter_map(|property| {
            let old = before
                .parameters
                .iter()
                .find(|old| old.name == property.name)?;
            (old.kind != property.kind)
                .then(|| (property.name.as_str(), property.kind.default_value()))
        })
        .collect();
    if changes.is_empty() {
        return Ok(());
    }
    let mut pending = component.children.clone();
    while let Some(id) = pending.pop() {
        let layer = current
            .entities
            .get(&id)
            .ok_or(AdapterError::PlanMismatch)?;
        pending.extend(&layer.children);
        for (field, name) in &layer.authored.bindings {
            if let Some(value) = changes.get(name.as_str())
                && !target
                    .entities
                    .get(&id)
                    .is_some_and(|entity| shows_default(entity, *field, value))
            {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "/entities/{id}: the bound layer must show the new default for {name}"
                )));
            }
        }
    }
    Ok(())
}

/// `component.bindProperty` steps for one layer's binding changes, recorded
/// in the planned supplement. `FigCraft` applies a property's default to a
/// layer bound to it, so a new binding must already show that default.
fn binding_steps(
    document: &Document,
    entity: &Entity,
    before: &BTreeMap<BindingField, String>,
    host: &str,
    planned: &mut SavedSupplement,
    pointer: &str,
) -> Result<Vec<CommandStep>, AdapterError> {
    let unsupported = |what: &str| {
        AdapterError::UnsupportedDocument(format!("{pointer}: {what} in {NODES_PROFILE_NAME}"))
    };
    let mut owner = document.parent_of(entity.id);
    let mut definition = None;
    while let Some(id) = owner {
        let candidate = document
            .entities
            .get(&id)
            .ok_or(AdapterError::PlanMismatch)?;
        if candidate.kind == EntityKind::Component {
            definition = candidate.authored.component.as_ref();
            break;
        }
        owner = document.parent_of(id);
    }
    if entity.authored.bindings.get(&BindingField::Slot) != before.get(&BindingField::Slot) {
        return Err(AdapterError::UnsupportedDocument(format!(
            "{pointer}: slot target bindings are read-only"
        )));
    }
    let field_name = |field: BindingField| match field {
        BindingField::Visible => "visible",
        BindingField::TextContent => "characters",
        BindingField::Component => "mainComponent",
        BindingField::Slot => "slot",
    };
    let mut steps = Vec::new();
    let layer = host_ref(host);
    for (field, name) in &entity.authored.bindings {
        if before.get(field) == Some(name) {
            continue;
        }
        let default = definition
            .and_then(|definition| {
                definition
                    .parameters
                    .iter()
                    .find(|parameter| &parameter.name == name)
            })
            .map(|parameter| parameter.kind.default_value())
            .ok_or_else(|| unsupported("a binding names no parameter of its component"))?;
        if !shows_default(entity, *field, &default) {
            return Err(unsupported(
                "FigCraft sets a bound layer to the property default, which this layer does not show",
            ));
        }
        steps.push(CommandStep {
            command: "component.bindProperty".to_owned(),
            params: json!({"layer": layer, "property": name, "field": field_name(*field)}),
            name: None,
        });
    }
    for field in before.keys() {
        if !entity.authored.bindings.contains_key(field) {
            steps.push(CommandStep {
                command: "component.bindProperty".to_owned(),
                params: json!({"layer": layer, "property": "", "field": field_name(*field)}),
                name: None,
            });
        }
    }
    let bindings: BTreeMap<String, String> = entity
        .authored
        .bindings
        .iter()
        .map(|(field, name)| (field_name(*field).to_owned(), name.clone()))
        .collect();
    if bindings.is_empty() {
        planned.bindings.remove(host);
    } else {
        planned.bindings.insert(host.to_owned(), bindings);
    }
    Ok(steps)
}

fn size_params(
    entity: &Entity,
    params: &mut Map<String, Value>,
    pointer: &str,
) -> Result<(), AdapterError> {
    for (intent, axis, length) in [
        (&entity.authored.width, "sizingH", "width"),
        (&entity.authored.height, "sizingV", "height"),
    ] {
        match intent {
            SizeIntent::Fixed(value) => {
                params.insert(axis.to_owned(), json!("fixed"));
                params.insert(length.to_owned(), json!(value));
            }
            SizeIntent::Auto if is_frame_like(&entity.kind) => {
                params.insert(axis.to_owned(), json!("hug"));
            }
            // Text hugs through its auto-resize mode (text_params).
            SizeIntent::Auto if entity.kind == EntityKind::Text => {}
            SizeIntent::Fill => {
                params.insert(axis.to_owned(), json!("fill"));
            }
            _ => {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "{pointer}: sizing {intent:?} has no FigCraft form for this layer"
                )));
            }
        }
    }
    Ok(())
}

fn layout_params(entity: &Entity, params: &mut Map<String, Value>) -> Result<(), AdapterError> {
    if !matches!(entity.kind, EntityKind::Container | EntityKind::Component) {
        return Ok(());
    }
    let layout = &entity.authored.layout;
    match (layout.family, layout.direction) {
        (LayoutFamily::Freeform, _) => {
            params.insert("layout".to_owned(), Value::Null);
        }
        (LayoutFamily::Stack, direction) => {
            params.insert(
                "layout".to_owned(),
                json!(if direction == FlowDirection::Row {
                    "horizontal"
                } else {
                    "vertical"
                }),
            );
            params.insert("gap".to_owned(), json!(layout.gap));
            params.insert(
                "padding".to_owned(),
                json!([
                    layout.padding.top,
                    layout.padding.right,
                    layout.padding.bottom,
                    layout.padding.left
                ]),
            );
            let align = match layout.align {
                Align::Start => "min",
                Align::Center => "center",
                Align::End => "max",
                Align::Stretch => {
                    return Err(AdapterError::UnsupportedDocument(
                        "stretch alignment has no FigCraft auto layout form".to_owned(),
                    ));
                }
            };
            params.insert("crossAlign".to_owned(), json!(align));
            let main = MAIN_ALIGNMENTS
                .iter()
                .find_map(|(key, align)| (*align == layout.stack.main_align).then_some(key))
                .ok_or_else(|| {
                    AdapterError::UnsupportedDocument("unknown stack main alignment".to_owned())
                })?;
            params.insert("mainAlign".to_owned(), json!(main));
            params.insert("wrap".to_owned(), json!(layout.stack.wrap.is_some()));
            if let Some(wrap) = layout.stack.wrap {
                params.insert("crossGap".to_owned(), json!(wrap.cross_gap));
                params.insert(
                    "contentAlign".to_owned(),
                    json!(if wrap.distribute_lines {
                        "spaceBetween"
                    } else {
                        "auto"
                    }),
                );
            }
            if entity
                .authored
                .visual
                .stroke
                .is_some_and(|stroke| stroke.align == StrokeAlign::Inside)
            {
                params.insert("strokesIncluded".to_owned(), json!(false));
            }
        }
        (family, _) => {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{family:?} layout is outside {NODES_PROFILE_NAME}"
            )));
        }
    }
    Ok(())
}

#[expect(
    clippy::too_many_lines,
    reason = "one host key per mapped property keeps each refusal next to its mapping"
)]
fn entity_params(
    document: &Document,
    entity: &Entity,
    in_flow: bool,
    pointer: &str,
) -> Result<Map<String, Value>, AdapterError> {
    let mut params = Map::new();
    if let Some(name) = &entity.name {
        params.insert("name".to_owned(), json!(name));
    }
    size_params(entity, &mut params, pointer)?;
    if matches!(entity.kind, EntityKind::Instance { .. }) {
        // An instance's appearance comes from its component and overrides.
        if !in_flow {
            params.insert("x".to_owned(), json!(entity.authored.position.x));
            params.insert("y".to_owned(), json!(entity.authored.position.y));
        }
        return Ok(params);
    }
    layout_params(entity, &mut params)?;
    let is_text = entity.kind == EntityKind::Text;
    if is_text {
        if entity.authored.fill.is_some() {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{pointer}: a text box fill has no FigCraft form; glyph colour is the text style colour"
            )));
        }
        text_params(document, entity, &mut params, pointer)?;
    } else {
        let fills = match &entity.authored.fill {
            None => json!([]),
            Some(color) => {
                json!([
                    color_hex(color).ok_or_else(|| AdapterError::UnrepresentableValue {
                        pointer: format!("{pointer}/fill"),
                    })?
                ])
            }
        };
        params.insert("fills".to_owned(), fills);
    }
    let visual = &entity.authored.visual;
    let turns = quarter_turns(visual.rotation);
    let origin = if visual.rotation == 0.0 {
        None
    } else {
        let (SizeIntent::Fixed(width), SizeIntent::Fixed(height), Some(turns), false, false) = (
            &entity.authored.width,
            &entity.authored.height,
            turns,
            in_flow,
            is_text,
        ) else {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{pointer}: only right-angle rotations of fixed-size freeform layers map exactly in {NODES_PROFILE_NAME}"
            )));
        };
        // The rotated origin FigCraft reports for this unrotated box.
        let (half_width, half_height) = (width / 2.0, height / 2.0);
        let (dx, dy) = turn(turns, (-half_width, -half_height));
        let position = entity.authored.position;
        Some((position.x + half_width + dx, position.y + half_height + dy))
    };
    if !is_text {
        let figcraft = -visual.rotation;
        let figcraft = if figcraft <= -180.0 {
            figcraft + 360.0
        } else {
            figcraft
        };
        params.insert(
            "rotation".to_owned(),
            json!(if figcraft == 0.0 { 0.0 } else { figcraft }),
        );
    }
    params.insert("visible".to_owned(), json!(visual.visible));
    params.insert("opacity".to_owned(), json!(visual.opacity));
    let radii = visual.corner_radius;
    if is_text {
        if !radii.is_zero() || visual.stroke.is_some() {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{pointer}: corner radii and strokes on text are outside {NODES_PROFILE_NAME}"
            )));
        }
    } else if !matches!(entity.kind, EntityKind::Shape(ShapeKind::Ellipse)) {
        params.insert(
            "cornerRadius".to_owned(),
            json!([
                radii.top_left,
                radii.top_right,
                radii.bottom_right,
                radii.bottom_left
            ]),
        );
    }
    match &visual.stroke {
        _ if is_text => {}
        None => {
            params.insert("strokes".to_owned(), json!([]));
        }
        Some(stroke) => {
            let color =
                color_hex(&stroke.color).ok_or_else(|| AdapterError::UnrepresentableValue {
                    pointer: format!("{pointer}/stroke"),
                })?;
            params.insert("strokes".to_owned(), json!([color]));
            params.insert("strokeWeight".to_owned(), json!(stroke.width));
            params.insert(
                "strokeSides".to_owned(),
                json!(
                    stroke
                        .sides
                        .map(|sides| [sides.top, sides.right, sides.bottom, sides.left])
                ),
            );
            let align = match stroke.align {
                StrokeAlign::Inside => "inside",
                StrokeAlign::Center => "center",
                StrokeAlign::Outside => "outside",
            };
            params.insert("strokeAlign".to_owned(), json!(align));
        }
    }
    if matches!(entity.kind, EntityKind::Container | EntityKind::Component) {
        params.insert("clip".to_owned(), json!(visual.clip_content));
    } else if visual.clip_content {
        return Err(AdapterError::UnsupportedDocument(format!(
            "{pointer}: content clipping applies to frames in {NODES_PROFILE_NAME}"
        )));
    }
    if !in_flow {
        let (x, y) = origin.unwrap_or((entity.authored.position.x, entity.authored.position.y));
        params.insert("x".to_owned(), json!(x));
        params.insert("y".to_owned(), json!(y));
    }
    Ok(params)
}

/// Plans `figcraft-cli run` steps that make the host layer tree equal
/// `document`, verified by re-importing a simulated snapshot.
///
/// # Errors
///
/// Rejects changes to opaque layers, kind changes, layers absent from the
/// document (unless `retain_unmanaged` or `allow_deletions`), values without a
/// `FigCraft` form, and any plan that does not re-import to `document`.
pub fn plan_nodes(
    document: &Document,
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    options: &HostOptions,
) -> Result<NodePlan, AdapterError> {
    plan_nodes_with(document, snapshot, correspondence, options, None)
}

/// [`plan_nodes`] with the saved-file supplement used for the import.
///
/// # Errors
///
/// As [`plan_nodes`]; also rejects changes to component definitions and
/// bindings, instance overrides, component swaps, and structure changes
/// inside components.
pub fn plan_nodes_with(
    document: &Document,
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    options: &HostOptions,
    supplement: Option<&SavedSupplement>,
) -> Result<NodePlan, AdapterError> {
    plan_nodes_in(
        document,
        snapshot,
        correspondence,
        options,
        NodeContext {
            supplement,
            variables: None,
        },
    )
}

/// [`plan_nodes_with`] with variables: token bindings are written with
/// `variable.bind`. The document's tokens must equal the host's variables
/// (plan and apply variables first), and variable modes are read-only.
///
/// # Errors
///
/// As [`plan_nodes_with`]; also rejects token or mode differences and
/// bindings to tokens without a host variable.
#[expect(
    clippy::too_many_lines,
    reason = "plan stages stay together so each refusal is auditable"
)]
pub fn plan_nodes_in(
    document: &Document,
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    options: &HostOptions,
    context: NodeContext<'_>,
) -> Result<NodePlan, AdapterError> {
    let supplement = context.supplement;
    let completed = complete_snapshot(snapshot);
    let snapshot = &completed;
    let current = import_nodes_in(snapshot, correspondence, context)?;
    if current.document.tokens != document.tokens
        || current.document.token_collections != document.token_collections
    {
        return Err(AdapterError::UnsupportedDocument(
            "the document's tokens differ from the host's variables; plan and apply the variables first"
                .to_owned(),
        ));
    }
    if current.document.token_mode_selections != document.token_mode_selections {
        return Err(AdapterError::UnsupportedDocument(format!(
            "variable modes are read-only in {NODES_PROFILE_NAME}"
        )));
    }
    let variable_of: BTreeMap<EntityId, String> = context
        .variables
        .map(|variables| {
            variables
                .correspondence
                .variables
                .iter()
                .map(|(variable, token)| (*token, variable.clone()))
                .collect()
        })
        .unwrap_or_default();
    let protected = protect_structural_definitions(&current.document, document)?;
    let host_of: BTreeMap<EntityId, String> = current
        .correspondence
        .nodes
        .iter()
        .map(|(host, entity)| (*entity, host.clone()))
        .collect();
    let mut steps = Vec::new();
    let mut created = Vec::new();
    let mut planned = current.correspondence.clone();
    planned.document = Some(document.id);

    for host in &current.repaired {
        let entity = current.correspondence.nodes[host];
        if document.entities.contains_key(&entity) {
            steps.push(CommandStep {
                command: "node.set".to_owned(),
                params: json!({"ids": [host_ref(host)], "pluginData": {NUIF_ID_KEY: entity.to_string()}}),
                name: None,
            });
        }
    }
    let mut removed = Vec::new();
    for (entity, host) in &host_of {
        if document.entities.contains_key(entity) {
            continue;
        }
        if current
            .document
            .entities
            .get(entity)
            .is_some_and(|existing| existing.kind == EntityKind::Component)
        {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "deleting component {host} is outside this profile"
            )));
        }
        if options.allow_deletions {
            removed.push(host_ref(host));
        } else if !options.retain_unmanaged {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "layer {host} is not in the document"
            )));
        }
    }
    if !removed.is_empty() {
        steps.push(CommandStep {
            command: "edit.delete".to_owned(),
            params: json!({"ids": removed}),
            name: None,
        });
    }

    // Component definitions, then bindings, before any instance uses them.
    let existing_references: BTreeMap<EntityId, Value> = host_of
        .iter()
        .map(|(entity, host)| (*entity, host_ref(host)))
        .collect();
    let mut planned_supplement = supplement.cloned();
    let mut deferred: Vec<CommandStep> = Vec::new();
    for (id, entity) in &document.entities {
        let Some(existing) = current.document.entities.get(id) else {
            if entity.authored.component.is_some() {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "/entities/{id}: creating components is outside {NODES_PROFILE_NAME}"
                )));
            }
            if !entity.authored.bindings.is_empty() {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "/entities/{id}: bindings on new layers are outside {NODES_PROFILE_NAME}"
                )));
            }
            continue;
        };
        if existing.authored.component != entity.authored.component {
            let (Some(before), Some(after)) =
                (&existing.authored.component, &entity.authored.component)
            else {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "/entities/{id}: adding or removing a component definition is outside {NODES_PROFILE_NAME}"
                )));
            };
            check_bound_defaults(&current.document, document, existing, before, after)?;
            steps.extend(definition_steps(
                before,
                after,
                &host_ref(&host_of[id]),
                &existing_references,
                &format!("/entities/{id}"),
            )?);
        }
    }
    for (id, entity) in &document.entities {
        let Some(existing) = current.document.entities.get(id) else {
            continue;
        };
        if existing.authored.bindings == entity.authored.bindings {
            continue;
        }
        let pointer = format!("/entities/{id}");
        let planned = planned_supplement.as_mut().ok_or_else(|| {
            AdapterError::UnsupportedDocument(format!(
                "{pointer}: binding plans need the saved file"
            ))
        })?;
        steps.extend(binding_steps(
            document,
            entity,
            &existing.authored.bindings,
            &host_of[id],
            planned,
            &pointer,
        )?);
    }

    // Top-down: create, reparent and update; then fix child order.
    let mut references: BTreeMap<EntityId, Value> = host_of
        .iter()
        .map(|(entity, host)| (*entity, host_ref(host)))
        .collect();
    let mut queue: Vec<(EntityId, Option<EntityId>)> =
        document.roots.iter().map(|root| (*root, None)).collect();
    let mut visited = BTreeSet::new();
    while let Some((id, parent)) = queue.first().copied() {
        queue.remove(0);
        if !visited.insert(id) || protected.contains(&id) {
            continue;
        }
        let entity = document
            .entities
            .get(&id)
            .ok_or(AdapterError::PlanMismatch)?;
        let in_flow = parent.is_some_and(|parent| {
            document.entities[&parent].authored.layout.family == LayoutFamily::Stack
        });
        let pointer = format!("/entities/{id}");
        let parent_ref = parent.map(|parent| references[&parent].clone());
        if let Some(existing) = current.document.entities.get(&id) {
            let host = host_of[&id].clone();
            if std::mem::discriminant(&existing.kind) != std::mem::discriminant(&entity.kind)
                || matches!(existing.kind, EntityKind::Unknown(_)) && existing != entity
            {
                return Err(AdapterError::UnsupportedHostChange(format!(
                    "layer {host} changes kind or opaque content"
                )));
            }
            if let (
                EntityKind::Instance { component: before },
                EntityKind::Instance { component: after },
            ) = (&existing.kind, &entity.kind)
            {
                if before != after {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: swapping an instance's component is outside {NODES_PROFILE_NAME}"
                    )));
                }
                let empty = InstanceState::default();
                let wanted = entity.authored.instance.as_ref().unwrap_or(&empty);
                let present = existing.authored.instance.as_ref().unwrap_or(&empty);
                let switches_variant = switches_variant(present, wanted);
                if switches_variant
                    && document
                        .entities
                        .get(after)
                        .and_then(|entity| entity.authored.component.as_ref())
                        .is_some_and(|definition| definition.alternate_trees().next().is_some())
                    && (!wanted.overrides.is_empty() || !present.overrides.is_empty())
                {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: reset overrides before switching a structural variant"
                    )));
                }
                if wanted.overrides != present.overrides {
                    let targets = instance_targets(snapshot, &host, &current.correspondence)
                        .ok_or_else(|| {
                            AdapterError::UnsupportedDocument(format!(
                                "{pointer}: the instance's children do not match its main component"
                            ))
                        })?;
                    steps.extend(override_steps(
                        document,
                        &host,
                        &targets,
                        &wanted.overrides,
                        &present.overrides,
                        &variable_of,
                        &pointer,
                    )?);
                }
                let redefined = current
                    .document
                    .entities
                    .get(after)
                    .map(|entity| &entity.authored.component)
                    != document
                        .entities
                        .get(after)
                        .map(|entity| &entity.authored.component);
                if wanted.parameters != present.parameters || redefined {
                    let properties = instance_properties(
                        document,
                        &current.document,
                        *after,
                        wanted,
                        present,
                        false,
                        &references,
                    )?;
                    if !properties.is_empty() {
                        deferred.push(CommandStep {
                            command: "instance.setProperties".to_owned(),
                            params: json!({"ids": [host_ref(&host)], "properties": properties}),
                            name: None,
                        });
                    }
                }
                deferred.extend(slot_steps(
                    &host_ref(&host),
                    wanted,
                    present,
                    &references,
                    switches_variant,
                )?);
            }
            let existing_parent = current.document.parent_of(id);
            if existing_parent != parent {
                if inside_component(document, parent)
                    || inside_component(&current.document, existing_parent)
                {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: structure changes inside components are outside {NODES_PROFILE_NAME}"
                    )));
                }
                let mut params = json!({"ids": [host_ref(&host)]});
                if let Some(parent_ref) = &parent_ref {
                    params["parent"] = parent_ref.clone();
                } else {
                    return Err(AdapterError::UnsupportedHostChange(format!(
                        "moving layer {host} to the page is outside this profile"
                    )));
                }
                steps.push(CommandStep {
                    command: "node.reparent".to_owned(),
                    params,
                    name: None,
                });
            }
            if !matches!(entity.kind, EntityKind::Unknown(_)) {
                let wanted = entity_params(document, entity, in_flow, &pointer)?;
                let existing_in_flow = existing_parent.is_some_and(|parent| {
                    current.document.entities[&parent].authored.layout.family == LayoutFamily::Stack
                });
                let present = entity_params(
                    &current.document,
                    existing,
                    existing_in_flow && existing_parent == parent,
                    &pointer,
                )
                .unwrap_or_default();
                let mut changed = Map::new();
                for (key, value) in wanted {
                    if present.get(&key) != Some(&value) {
                        changed.insert(key, value);
                    }
                }
                if existing.extensions.0.get(STYLES_NAMESPACE)
                    != entity.extensions.0.get(STYLES_NAMESPACE)
                {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: named styles are read-only in {NODES_PROFILE_NAME}"
                    )));
                }
                if let Some(styles) = entity.extensions.0.get(STYLES_NAMESPACE) {
                    let styles: Map<String, Value> =
                        serde_json::from_slice(&styles.bytes).unwrap_or_default();
                    if let Some(key) = changed.keys().find(|key| {
                        styles
                            .keys()
                            .any(|kind| styled_keys(kind).contains(&key.as_str()))
                    }) {
                        return Err(AdapterError::UnsupportedDocument(format!(
                            "{pointer}: {key} follows a named style; change the style in FigCraft"
                        )));
                    }
                }
                // A literal write detaches a host binding, so the bindings
                // it carries are bound again after it.
                let rewritten: BTreeSet<nuif_core::BoundProperty> = changed
                    .keys()
                    .flat_map(|key| bound_by_key(key, entity.kind == EntityKind::Text))
                    .copied()
                    .collect();
                if !changed.is_empty() {
                    changed.insert("ids".to_owned(), json!([host_ref(&host)]));
                    steps.push(CommandStep {
                        command: "node.set".to_owned(),
                        params: Value::Object(changed),
                        name: None,
                    });
                }
                steps.extend(bind_steps(
                    &host_ref(&host),
                    &entity.authored.token_bindings,
                    &existing.authored.token_bindings,
                    &rewritten,
                    &variable_of,
                    &pointer,
                )?);
            }
        } else {
            if inside_component(document, parent) {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "{pointer}: structure changes inside components are outside {NODES_PROFILE_NAME}"
                )));
            }
            if let EntityKind::Instance { component } = entity.kind {
                let state = entity.authored.instance.clone().unwrap_or_default();
                if !state.overrides.is_empty() {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: overrides on a new instance are planned once it exists"
                    )));
                }
                let main = references.get(&component).cloned().ok_or_else(|| {
                    AdapterError::UnsupportedDocument(format!(
                        "{pointer}: the instance's component is not in the host"
                    ))
                })?;
                let mut params = json!({"component": main});
                if let Some(parent_ref) = &parent_ref {
                    params["parent"] = parent_ref.clone();
                }
                let name = format!("n{}", created.len());
                let placeholder = format!("{PLAN_NODE_PREFIX}{id}");
                created.push((steps.len(), placeholder.clone()));
                steps.push(CommandStep {
                    command: "instance.create".to_owned(),
                    params,
                    name: Some(name.clone()),
                });
                let reference = json!({"$ref": name});
                let mut props = entity_params(document, entity, in_flow, &pointer)?;
                props.insert(
                    "pluginData".to_owned(),
                    json!({NUIF_ID_KEY: id.to_string()}),
                );
                props.insert("ids".to_owned(), json!([reference.clone()]));
                steps.push(CommandStep {
                    command: "node.set".to_owned(),
                    params: Value::Object(props),
                    name: None,
                });
                if !state.parameters.is_empty() {
                    let properties = instance_properties(
                        document,
                        &current.document,
                        component,
                        &state,
                        &InstanceState::default(),
                        true,
                        &references,
                    )?;
                    if !properties.is_empty() {
                        deferred.push(CommandStep {
                            command: "instance.setProperties".to_owned(),
                            params: json!({"ids": [reference.clone()], "properties": properties}),
                            name: None,
                        });
                    }
                }
                deferred.extend(slot_steps(
                    &reference,
                    &state,
                    &InstanceState::default(),
                    &references,
                    false,
                )?);
                planned.nodes.insert(placeholder, id);
                references.insert(id, reference);
                continue;
            }
            let kind = match entity.kind {
                EntityKind::Container => "frame",
                EntityKind::Shape(ShapeKind::Rectangle) => "rectangle",
                EntityKind::Shape(ShapeKind::Ellipse) => "ellipse",
                EntityKind::Text => "text",
                _ => {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: only frames, rectangles, ellipses, text and instances can be created"
                    )));
                }
            };
            let mut props = entity_params(document, entity, in_flow, &pointer)?;
            props.insert(
                "pluginData".to_owned(),
                json!({NUIF_ID_KEY: id.to_string()}),
            );
            let mut params = json!({"type": kind, "props": props});
            if let Some(parent_ref) = &parent_ref {
                params["parent"] = parent_ref.clone();
            }
            let name = format!("n{}", created.len());
            let placeholder = format!("{PLAN_NODE_PREFIX}{id}");
            created.push((steps.len(), placeholder.clone()));
            steps.push(CommandStep {
                command: "node.create".to_owned(),
                params,
                name: Some(name.clone()),
            });
            steps.extend(bind_steps(
                &json!({"$ref": name}),
                &entity.authored.token_bindings,
                &BTreeMap::new(),
                &BTreeSet::new(),
                &variable_of,
                &pointer,
            )?);
            planned.nodes.insert(placeholder, id);
            references.insert(id, json!({"$ref": name}));
        }
        if !matches!(entity.kind, EntityKind::Unknown(_)) {
            queue.extend(entity.children.iter().map(|child| (*child, Some(id))));
        }
    }

    steps.append(&mut deferred);
    // Child order, against the order the steps above produce.
    let simulated = simulate(snapshot, &steps, &created)?;
    let planned_context = NodeContext {
        supplement: planned_supplement.as_ref(),
        variables: context.variables,
    };
    let ordering = import_nodes_in(&simulated, &planned, planned_context)?;
    for (id, entity) in &document.entities {
        if protected.contains(id) {
            continue;
        }
        let Some(observed) = ordering.document.entities.get(id) else {
            continue;
        };
        if observed.children == entity.children {
            continue;
        }
        let mut order = observed.children.clone();
        for (index, child) in entity.children.iter().enumerate() {
            if order.get(index) == Some(child) {
                continue;
            }
            let reference = references
                .get(child)
                .cloned()
                .ok_or(AdapterError::PlanMismatch)?;
            steps.push(CommandStep {
                command: "node.reorder".to_owned(),
                params: json!({"id": reference, "index": index}),
                name: None,
            });
            order.retain(|candidate| candidate != child);
            order.insert(index.min(order.len()), *child);
        }
    }

    let simulated = simulate(snapshot, &steps, &created)?;
    let reimported = import_nodes_in(&simulated, &planned, planned_context)?;
    let mut observed = reimported.document.clone();
    if options.retain_unmanaged {
        observed
            .entities
            .retain(|id, _| document.entities.contains_key(id));
        observed
            .roots
            .retain(|id| document.entities.contains_key(id));
    }
    if observed != *document {
        return Err(AdapterError::PlanMismatch);
    }
    let correspondences = planned
        .nodes
        .iter()
        .filter(|(_, entity)| document.entities.contains_key(entity))
        .map(|(host, entity)| HostCorrespondenceRecord {
            target: CorrespondenceTarget::Entity { id: *entity },
            host_object_id: host.clone(),
            host_property: None,
        })
        .collect();
    let mut report = host_report(document, HostDirection::Export, Vec::new(), correspondences)?;
    NODES_PROFILE_NAME.clone_into(&mut report.profile);
    Ok(NodePlan {
        steps,
        planned_correspondence: planned,
        created,
        report,
    })
}

fn host_ref(host: &str) -> Value {
    host.parse::<u64>()
        .map_or_else(|_| json!(host), |id| json!(id))
}

fn reference_id(value: &Value, names: &BTreeMap<String, String>) -> Option<String> {
    match value {
        Value::Number(number) => number.as_u64().map(|id| id.to_string()),
        Value::String(text) => Some(text.clone()),
        Value::Object(object) => object
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|name| names.get(name).cloned()),
        _ => None,
    }
}

fn find_path(nodes: &[Value], id: &str) -> Option<Vec<usize>> {
    for (index, node) in nodes.iter().enumerate() {
        if host_id(node).ok().as_deref() == Some(id) {
            return Some(vec![index]);
        }
        if let Some(mut path) = find_path(children(node), id) {
            path.insert(0, index);
            return Some(path);
        }
    }
    None
}

fn node_at<'a>(roots: &'a mut [Value], path: &[usize]) -> Option<&'a mut Value> {
    let (first, rest) = path.split_first()?;
    let mut node = roots.get_mut(*first)?;
    for index in rest {
        node = node.get_mut("children")?.as_array_mut()?.get_mut(*index)?;
    }
    Some(node)
}

fn detach(roots: &mut Vec<Value>, id: &str) -> Option<Value> {
    let path = find_path(roots, id)?;
    if let [index] = path[..] {
        return Some(roots.remove(index));
    }
    let (last, parent_path) = path.split_last()?;
    let parent = node_at(roots, parent_path)?;
    Some(parent.get_mut("children")?.as_array_mut()?.remove(*last))
}

fn apply_props(node: &mut Value, params: &Map<String, Value>) {
    let Some(object) = node.as_object_mut() else {
        return;
    };
    for (key, value) in params {
        match key.as_str() {
            "strokeSides" if value.is_null() => {
                object.remove("strokeSides");
            }
            "fontStyle" if object.contains_key("fontWeight") => {
                if let Some(style) = value.as_str() {
                    object.insert("fontWeight".to_owned(), json!(style_weight(style)));
                }
                object.insert(key.clone(), value.clone());
            }
            "name" | "width" | "height" | "x" | "y" | "visible" | "opacity" | "cornerRadius"
            | "strokeWeight" | "strokeAlign" | "clip" | "rotation" | "fontFamily" | "fontStyle"
            | "fontSize" | "lineHeight" | "letterSpacing" | "textAlign" | "strokeSides" => {
                object.insert(key.clone(), value.clone());
            }
            // One style over the whole text stays over the whole new text.
            "characters" => {
                object.insert(key.clone(), value.clone());
                let length = value.as_str().map_or(0, |text| text.encode_utf16().count());
                if let Some(Value::Array(ranges)) = object.get_mut("textStyleRanges")
                    && let [range] = ranges.as_mut_slice()
                    && let Some(end) = range.get_mut(1)
                {
                    *end = json!(length);
                }
            }
            "textAutoResize" => {
                // FigCraft derives a text's sizing from its auto-resize mode.
                let mode = value.as_str().unwrap_or_default();
                object.insert(key.clone(), value.clone());
                let sizing = object.entry("sizing").or_insert_with(|| json!({}));
                for axis in ["horizontal", "vertical"] {
                    let hugs = match mode {
                        "widthAndHeight" => true,
                        "height" => axis == "vertical",
                        _ => false,
                    };
                    let current = sizing.get(axis).and_then(Value::as_str).unwrap_or("fixed");
                    if hugs {
                        sizing[axis] = json!("hug");
                    } else if current == "hug" {
                        sizing[axis] = json!("fixed");
                    }
                }
            }
            "strokes" => {
                let strokes: Vec<Value> = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|color| json!({"type": "solid", "color": color}))
                    .collect();
                object.insert("strokes".to_owned(), Value::Array(strokes));
            }
            "sizingH" | "sizingV" => {
                let axis = if key == "sizingH" {
                    "horizontal"
                } else {
                    "vertical"
                };
                let sizing = object.entry("sizing").or_insert_with(|| json!({}));
                sizing[axis] = value.clone();
            }
            "layout" => {
                let mode = value.as_str().unwrap_or("none");
                let layout = object.entry("layout").or_insert_with(|| {
                    json!({"mode": "none", "gap": 0.0, "padding": [0.0, 0.0, 0.0, 0.0], "crossAlign": "min", "mainAlign": "min", "wrap": false})
                });
                layout["mode"] = json!(mode);
            }
            "gap" | "crossGap" | "padding" | "crossAlign" | "mainAlign" | "contentAlign"
            | "wrap" | "strokesIncluded" => {
                let layout = object
                    .entry("layout")
                    .or_insert_with(|| json!({"mode": "none"}));
                layout[key.as_str()] = value.clone();
            }
            "fills" => {
                let fills: Vec<Value> = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|color| json!({"type": "solid", "color": color}))
                    .collect();
                object.insert("fills".to_owned(), Value::Array(fills));
            }
            "pluginData" => {
                let data = object.entry("pluginData").or_insert_with(|| json!({}));
                if let (Some(data), Some(new)) = (data.as_object_mut(), value.as_object()) {
                    for (key, value) in new {
                        data.insert(key.clone(), value.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

/// `FigCraft` override groups that `node.set` keys record on an instance
/// layer, as `node.get` reports them.
fn override_groups(key: &str, root: bool) -> &'static [&'static str] {
    match key {
        "fills" => &["fills"],
        "visible" => &["visible"],
        "opacity" => &["opacity"],
        "cornerRadius" => &["corners"],
        "strokes" | "strokeWeight" | "strokeAlign" | "strokeSides" => &["strokes"],
        "gap" | "crossGap" => &["gap"],
        "padding" => &["padding"],
        "mainAlign" | "crossAlign" | "contentAlign" => &["alignment"],
        "characters" => &["characters"],
        "fontFamily" | "fontStyle" | "fontSize" | "lineHeight" | "letterSpacing" | "textAlign"
        | "textAutoResize" => &["textStyle"],
        "width" | "height" if !root => &["size"],
        "sizingH" | "sizingV" if !root => &["resizing"],
        _ => &[],
    }
}

/// Whether the layer at `path` is an instance (`Some(true)`) or a layer
/// inside one (`Some(false)`).
fn instance_layer(roots: &[Value], path: &[usize]) -> Option<bool> {
    for depth in (1..=path.len()).rev() {
        let mut node = roots.get(path[0])?;
        for index in &path[1..depth] {
            node = children(node).get(*index)?;
        }
        if node_type(node) == "INSTANCE" {
            return Some(depth == path.len());
        }
    }
    None
}

fn track_overrides(node: &mut Value, params: &Map<String, Value>, root: bool) {
    let mut groups: Vec<String> = node
        .get("overrides")
        .and_then(Value::as_array)
        .map(|groups| {
            groups
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    for key in params.keys() {
        for group in override_groups(key, root) {
            if !groups.iter().any(|known| known == group) {
                groups.push((*group).to_owned());
            }
        }
    }
    if !groups.is_empty() {
        groups.sort();
        node["overrides"] = json!(groups);
    }
}

/// Restores one override group of an instance layer from the main
/// component's corresponding layer, as `component.resetOverride` does.
fn reset_override(roots: &mut [Value], id: &str, group: &str) -> Option<()> {
    let path = find_path(roots, id)?;
    // The enclosing instance and the index path from it to the layer; a
    // nested instance's own values are reset from its outer instance.
    let nested = matches!(group, "props" | "component");
    let deepest = if nested { path.len() - 1 } else { path.len() };
    let mut instance_depth = None;
    for depth in (1..=deepest).rev() {
        let mut node = roots.get(path[0])?;
        for index in &path[1..depth] {
            node = children(node).get(*index)?;
        }
        if node_type(node) == "INSTANCE" {
            instance_depth = Some(depth);
            break;
        }
    }
    let instance_depth = instance_depth?;
    let instance = node_at(roots, &path[..instance_depth])?.clone();
    let main_path = find_path(roots, &main_component(&instance)?)?;
    let mut source = node_at(roots, &main_path)?.clone();
    for index in &path[instance_depth..] {
        source = children(&source).get(*index)?.clone();
    }
    let keys: &[&str] = match group {
        "fills" => &["fills"],
        "visible" => &["visible"],
        "opacity" => &["opacity"],
        "corners" => &["cornerRadius"],
        "strokes" => &["strokes", "strokeWeight", "strokeAlign", "strokeSides"],
        "size" => &["width", "height"],
        "resizing" => &["sizing"],
        "characters" => &["characters"],
        "textStyle" => &[
            "fontFamily",
            "fontStyle",
            "fontWeight",
            "wordBreak",
            "fontSize",
            "lineHeight",
            "letterSpacing",
            "textAlign",
            "textAutoResize",
        ],
        "padding" | "gap" | "alignment" => &["layout"],
        "props" => &["componentProperties", "mainComponentName", "mainComponent"],
        _ => return None,
    };
    let node = node_at(roots, &path)?;
    let object = node.as_object_mut()?;
    for key in keys {
        match source.get(*key) {
            Some(value) => {
                object.insert((*key).to_owned(), value.clone());
            }
            None => {
                object.remove(*key);
            }
        }
    }
    if let Some(Value::Array(groups)) = object.get_mut("overrides") {
        groups.retain(|known| known != group);
        if groups.is_empty() {
            object.remove("overrides");
        }
    }
    Some(())
}

/// Host ids of an instance's layers by definition entity: the instance
/// itself for the root and each child matched by order to its main
/// component's (default variant's) layers.
fn instance_targets(
    snapshot: &NodeSnapshot,
    host: &str,
    correspondence: &NodeCorrespondence,
) -> Option<BTreeMap<EntityId, String>> {
    fn find<'a>(nodes: &'a [Value], id: &str) -> Option<&'a Value> {
        for node in nodes {
            if host_id(node).ok().as_deref() == Some(id) {
                return Some(node);
            }
            if let Some(found) = find(children(node), id) {
                return Some(found);
            }
        }
        None
    }
    fn parent_of<'a>(nodes: &'a [Value], id: &str) -> Option<&'a Value> {
        for node in nodes {
            if children(node)
                .iter()
                .any(|child| host_id(child).ok().as_deref() == Some(id))
            {
                return Some(node);
            }
            if let Some(found) = parent_of(children(node), id) {
                return Some(found);
            }
        }
        None
    }
    fn pair(
        instance: &[Value],
        definition: &[Value],
        correspondence: &NodeCorrespondence,
        out: &mut BTreeMap<EntityId, String>,
    ) -> Option<()> {
        if instance.len() != definition.len() {
            return None;
        }
        for (child, layer) in instance.iter().zip(definition) {
            let entity = correspondence.nodes.get(&host_id(layer).ok()?)?;
            out.insert(*entity, host_id(child).ok()?);
            if node_type(child) != "INSTANCE"
                && !child
                    .get("overrides")
                    .and_then(Value::as_array)
                    .is_some_and(|groups| groups.iter().any(|group| group == "slot"))
            {
                pair(children(child), children(layer), correspondence, out)?;
            }
        }
        Some(())
    }
    let instance = find(&snapshot.roots, host)?;
    let main_id = main_component(instance)?;
    let main = find(&snapshot.roots, &main_id)?;
    let definition = match parent_of(&snapshot.roots, &main_id) {
        Some(set)
            if node_type(set) == "COMPONENT_SET"
                && !correspondence.nodes.contains_key(&main_id) =>
        {
            children(set).first()?
        }
        _ => main,
    };
    let mut out = BTreeMap::new();
    pair(
        children(instance),
        children(definition),
        correspondence,
        &mut out,
    )?;
    Some(out)
}

/// `node.set` and `component.resetOverride` steps that turn an instance's
/// `present` overrides into `wanted`.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per override property keeps each host mapping and refusal auditable"
)]
fn override_steps(
    document: &Document,
    host: &str,
    targets: &BTreeMap<EntityId, String>,
    wanted: &[Override],
    present: &[Override],
    variable_of: &BTreeMap<EntityId, String>,
    pointer: &str,
) -> Result<Vec<CommandStep>, AdapterError> {
    let unsupported = |what: &str| {
        AdapterError::UnsupportedDocument(format!("{pointer}: {what} in {NODES_PROFILE_NAME}"))
    };
    let key = |item: &Override| (item.path.clone(), item.value.property());
    let wanted_map: BTreeMap<_, &Override> = wanted.iter().map(|item| (key(item), item)).collect();
    let present_map: BTreeMap<_, &Override> =
        present.iter().map(|item| (key(item), item)).collect();
    for item in wanted {
        let partner = match item.value {
            OverrideValue::Width(_) => Some("height"),
            OverrideValue::Height(_) => Some("width"),
            _ => None,
        };
        if let Some(partner) = partner
            && !wanted_map.contains_key(&(item.path.clone(), std::borrow::Cow::Borrowed(partner)))
        {
            return Err(unsupported("FigCraft overrides width and height together"));
        }
    }
    let target_of = |path: &[EntityId]| -> Result<(Value, Option<EntityId>), AdapterError> {
        match path {
            [] => Ok((host_ref(host), None)),
            [definition] => targets
                .get(definition)
                .map(|child| (host_ref(child), Some(*definition)))
                .ok_or_else(|| unsupported("an override addresses a layer the instance lacks")),
            _ => Err(unsupported(
                "overrides inside nested instances are not planned",
            )),
        }
    };
    let mut steps = Vec::new();
    let mut sizes: BTreeSet<Vec<EntityId>> = BTreeSet::new();
    for (entry, item) in &wanted_map {
        if present_map.get(entry) == Some(item) {
            continue;
        }
        let (target, definition) = target_of(&item.path)?;
        if let OverrideValue::Binding { property, token } = &item.value {
            let variable = token
                .map(|token| {
                    variable_of.get(&token).cloned().ok_or_else(|| {
                        unsupported(&format!("token {token} has no FigCraft variable"))
                    })
                })
                .transpose()?;
            steps.push(CommandStep {
                command: "variable.bind".to_owned(),
                params: json!({"ids": [target], "field": bind_field(*property), "variable": variable}),
                name: None,
            });
            continue;
        }
        if let OverrideValue::Parameter { name, value } = &item.value {
            let value = match value {
                ParameterValue::Boolean(value) => json!(value),
                ParameterValue::Text(value) | ParameterValue::Enum(value) => json!(value),
                ParameterValue::Component(_) | ParameterValue::Slot(_) => {
                    return Err(unsupported(
                        "instance-swap values of nested instances are not planned",
                    ));
                }
            };
            steps.push(CommandStep {
                command: "instance.setProperties".to_owned(),
                params: json!({"ids": [target], "properties": {name.clone(): value}}),
                name: None,
            });
            continue;
        }
        let mut params = Map::new();
        match &item.value {
            OverrideValue::Fill(_)
                if definition
                    .and_then(|id| document.entities.get(&id))
                    .is_some_and(|layer| layer.kind == EntityKind::Text) =>
            {
                return Err(unsupported(
                    "a text layer's colour is part of its text override",
                ));
            }
            OverrideValue::Fill(color) => {
                let fills = match color {
                    None => json!([]),
                    Some(color) => json!([color_hex(color).ok_or_else(|| {
                        AdapterError::UnrepresentableValue {
                            pointer: format!("{pointer}/authored/instance"),
                        }
                    })?]),
                };
                params.insert("fills".to_owned(), fills);
            }
            OverrideValue::Visible(value) => {
                params.insert("visible".to_owned(), json!(value));
            }
            OverrideValue::Opacity(value) => {
                params.insert("opacity".to_owned(), json!(value));
            }
            OverrideValue::CornerRadius(radii) => {
                params.insert(
                    "cornerRadius".to_owned(),
                    json!([
                        radii.top_left,
                        radii.top_right,
                        radii.bottom_right,
                        radii.bottom_left
                    ]),
                );
            }
            OverrideValue::Stroke(None) => {
                params.insert("strokes".to_owned(), json!([]));
            }
            OverrideValue::Stroke(Some(stroke)) => {
                let color =
                    color_hex(&stroke.color).ok_or_else(|| AdapterError::UnrepresentableValue {
                        pointer: format!("{pointer}/authored/instance"),
                    })?;
                params.insert("strokes".to_owned(), json!([color]));
                params.insert("strokeWeight".to_owned(), json!(stroke.width));
                params.insert(
                    "strokeSides".to_owned(),
                    json!(stroke.sides.map(|sides| [
                        sides.top,
                        sides.right,
                        sides.bottom,
                        sides.left
                    ])),
                );
                let align = match stroke.align {
                    StrokeAlign::Inside => "inside",
                    StrokeAlign::Center => "center",
                    StrokeAlign::Outside => "outside",
                };
                params.insert("strokeAlign".to_owned(), json!(align));
            }
            OverrideValue::Width(_) | OverrideValue::Height(_) => {
                if !sizes.insert(item.path.clone()) {
                    continue;
                }
                let layer = definition
                    .and_then(|id| document.entities.get(&id))
                    .ok_or_else(|| unsupported("an instance's own size is its placement"))?;
                let mut resized = layer.clone();
                for (other, value) in &wanted_map {
                    if other.0 == item.path {
                        match &value.value {
                            OverrideValue::Width(width) => resized.authored.width = width.clone(),
                            OverrideValue::Height(height) => {
                                resized.authored.height = height.clone();
                            }
                            _ => {}
                        }
                    }
                }
                if resized.kind == EntityKind::Text {
                    return Err(unsupported("text sizes follow their auto-resize mode"));
                }
                size_params(&resized, &mut params, pointer)?;
            }
            OverrideValue::Layout(layout) => {
                let base = definition
                    .and_then(|id| document.entities.get(&id))
                    .map_or_else(LayoutStyle::default, |layer| layer.authored.layout.clone());
                let base = if definition.is_none() {
                    layout.clone()
                } else {
                    base
                };
                if (base.family, base.direction) != (layout.family, layout.direction)
                    || layout.family != LayoutFamily::Stack
                {
                    return Err(unsupported(
                        "an override cannot change the auto-layout mode",
                    ));
                }
                let mut probe = Entity::new(EntityId::new(1), EntityKind::Container);
                probe.authored.layout = layout.clone();
                let mut layout_params_map = Map::new();
                layout_params(&probe, &mut layout_params_map)?;
                layout_params_map.remove("layout");
                params.extend(layout_params_map);
            }
            OverrideValue::Text(text) => {
                let layer = definition
                    .and_then(|id| document.entities.get(&id))
                    .ok_or_else(|| unsupported("a text override needs a text layer"))?;
                let mut probe = layer.clone();
                probe.authored.text = Some(text.clone());
                text_params(document, &probe, &mut params, pointer)?;
            }
            OverrideValue::Rotation(_)
            | OverrideValue::ClipContent(_)
            | OverrideValue::Component(_)
            | OverrideValue::Binding { .. }
            | OverrideValue::Parameter { .. } => {
                return Err(unsupported(&format!(
                    "{} overrides are not planned",
                    item.value.property()
                )));
            }
        }
        params.insert("ids".to_owned(), json!([target]));
        steps.push(CommandStep {
            command: "node.set".to_owned(),
            params: Value::Object(params),
            name: None,
        });
    }
    for (entry, item) in &present_map {
        if wanted_map.contains_key(entry) {
            continue;
        }
        let (target, _) = target_of(&item.path)?;
        let groups: &[&str] = match item.value {
            OverrideValue::Fill(_) => &["fills"],
            OverrideValue::Visible(_) => &["visible"],
            OverrideValue::Opacity(_) => &["opacity"],
            OverrideValue::CornerRadius(_) => &["corners"],
            OverrideValue::Stroke(_) => &["strokes"],
            OverrideValue::Width(_) | OverrideValue::Height(_) => {
                if !sizes.insert(item.path.clone()) {
                    continue;
                }
                &["size", "resizing"]
            }
            OverrideValue::Layout(_) => &["padding", "gap", "alignment"],
            OverrideValue::Text(_) => &["characters", "textStyle", "fills"],
            OverrideValue::Binding { property, .. } => binding_groups(property),
            OverrideValue::Parameter { .. } => &["props"],
            OverrideValue::Rotation(_)
            | OverrideValue::ClipContent(_)
            | OverrideValue::Component(_) => {
                return Err(unsupported("this override cannot be reset"));
            }
        };
        for group in groups {
            steps.push(CommandStep {
                command: "component.resetOverride".to_owned(),
                params: json!({"id": target, "group": group}),
                name: None,
            });
        }
    }
    Ok(steps)
}

/// A new `INSTANCE` layer of `main` as `instance.create` makes it: the main
/// component's properties and children (with fresh ids), default property
/// values and no overrides.
fn instantiate(main: &Value, main_id: &str, placeholder: &str) -> Value {
    fn renumber(node: &mut Value, placeholder: &str, next: &mut usize) {
        if let Some(object) = node.as_object_mut() {
            object.insert("id".to_owned(), json!(format!("{placeholder}/{next}")));
            object.remove("overrides");
            *next += 1;
        }
        if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
            for child in children {
                renumber(child, placeholder, next);
            }
        }
    }
    let mut node = main.clone();
    let defaults: Map<String, Value> = main
        .get("componentPropertyDefinitions")
        .and_then(Value::as_object)
        .map(|definitions| {
            definitions
                .iter()
                .filter_map(|(name, definition)| {
                    Some((name.clone(), definition.get("default")?.clone()))
                })
                .collect()
        })
        .unwrap_or_default();
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        let mut next = 0;
        for child in children {
            renumber(child, placeholder, &mut next);
        }
    }
    if let Some(object) = node.as_object_mut() {
        for key in [
            "componentPropertyDefinitions",
            "pluginData",
            "overrides",
            "x",
            "y",
        ] {
            object.remove(key);
        }
        object.insert("id".to_owned(), json!(placeholder));
        object.insert("type".to_owned(), json!("INSTANCE"));
        object.insert("mainComponent".to_owned(), host_ref(main_id));
        if let Some(name) = main.get("name") {
            object.insert("mainComponentName".to_owned(), name.clone());
        }
        if !defaults.is_empty() {
            object.insert("componentProperties".to_owned(), Value::Object(defaults));
        }
    }
    node
}

/// Adds or removes one property value on every instance of `mains`.
fn update_instances(node: &mut Value, mains: &[String], name: &str, add: Option<&Value>) {
    if node_type(node) == "INSTANCE"
        && main_component(node).is_some_and(|main| mains.contains(&main))
        && let Some(object) = node.as_object_mut()
    {
        let values = object
            .entry("componentProperties")
            .or_insert_with(|| json!({}));
        if let Some(values) = values.as_object_mut() {
            match add {
                Some(default) => {
                    values.insert(name.to_owned(), default.clone());
                }
                None => {
                    values.remove(name);
                }
            }
        }
    }
    if let Some(children) = node.get_mut("children").and_then(Value::as_array_mut) {
        for child in children {
            update_instances(child, mains, name, add);
        }
    }
}

/// A property definition change on a component (or each variant of a set)
/// and its instances, as `FigCraft` makes it: new properties reach instances
/// at their default, deleted ones leave them, and a changed default leaves
/// instance values as they are.
fn edit_property(
    roots: &mut [Value],
    id: &str,
    name: &str,
    command: &str,
    params: &Map<String, Value>,
) -> Option<()> {
    let path = find_path(roots, id)?;
    let target = node_at(roots, &path)?.clone();
    let mains: Vec<String> = if node_type(&target) == "COMPONENT_SET" {
        children(&target)
            .iter()
            .filter_map(|variant| host_id(variant).ok())
            .collect()
    } else {
        vec![id.to_owned()]
    };
    for main in &mains {
        let path = find_path(roots, main)?;
        let node = node_at(roots, &path)?;
        let definitions = node
            .as_object_mut()?
            .entry("componentPropertyDefinitions")
            .or_insert_with(|| json!({}))
            .as_object_mut()?;
        match command {
            "component.addProperty" => {
                definitions.insert(
                    name.to_owned(),
                    json!({"type": params.get("type")?, "default": params.get("default")?}),
                );
            }
            "component.deleteProperty" => {
                definitions.remove(name);
            }
            _ => {
                definitions.get_mut(name)?["default"] = params.get("default")?.clone();
            }
        }
    }
    if command == "component.editProperty" {
        return Some(());
    }
    let add = (command == "component.addProperty")
        .then(|| params.get("default"))
        .flatten();
    for root in roots.iter_mut() {
        update_instances(root, &mains, name, add);
    }
    Some(())
}

/// Switches an instance of a set variant to the sibling variant that the
/// given variant property values select, as `instance.setProperties` does:
/// the instance is re-materialized from that variant and keeps its name,
/// position, `pluginData` and other property values. `None` when no variant
/// matches.
fn switch_variant(roots: &mut [Value], id: &str, properties: &Map<String, Value>) -> Option<()> {
    let path = find_path(roots, id)?;
    let node = node_at(roots, &path)?.clone();
    let Some(main_id) = main_component(&node) else {
        return Some(());
    };
    let main_path = find_path(roots, &main_id)?;
    let (_, set_path) = main_path.split_last()?;
    if set_path.is_empty() {
        return Some(());
    }
    let set = node_at(roots, set_path)?.clone();
    if node_type(&set) != "COMPONENT_SET" {
        return Some(());
    }
    let main = node_at(roots, &main_path)?.clone();
    let mut wanted: BTreeMap<String, String> = variant_values(main.get("name")?.as_str()?)?
        .into_iter()
        .collect();
    let mut changed = false;
    for (name, value) in properties {
        if let (Some(current), Some(value)) = (wanted.get_mut(name), value.as_str()) {
            changed |= current != value;
            value.clone_into(current);
        }
    }
    if !changed {
        return Some(());
    }
    let sibling = children(&set).iter().find(|variant| {
        variant
            .get("name")
            .and_then(Value::as_str)
            .and_then(variant_values)
            .is_some_and(|values| values.into_iter().collect::<BTreeMap<_, _>>() == wanted)
    })?;
    let sibling_id = host_id(sibling).ok()?;
    let mut replacement = instantiate(sibling, &sibling_id, id);
    if let (Some(object), Some(old)) = (replacement.as_object_mut(), node.as_object()) {
        object.insert("id".to_owned(), old.get("id")?.clone());
        for key in ["name", "x", "y", "pluginData", "componentProperties"] {
            if let Some(value) = old.get(key) {
                object.insert(key.to_owned(), value.clone());
            }
        }
    }
    *node_at(roots, &path)? = replacement;
    Some(())
}

fn slot_path(node: &Value, name: &str) -> Option<Vec<usize>> {
    fn visit(node: &Value, name: &str, path: &mut Vec<usize>) -> bool {
        if node.get("slot").and_then(Value::as_str) == Some(name) {
            return true;
        }
        for (index, child) in children(node).iter().enumerate() {
            if node_type(child) == "INSTANCE" {
                continue;
            }
            path.push(index);
            if visit(child, name, path) {
                return true;
            }
            path.pop();
        }
        false
    }
    let mut path = Vec::new();
    visit(node, name, &mut path).then_some(path)
}

fn simulate_slot(
    roots: &mut [Value],
    instance: &str,
    name: &str,
    insert: Option<(&str, usize, bool)>,
    step: usize,
) -> Option<()> {
    let instance_path = find_path(roots, instance)?;
    let node = node_at(roots, &instance_path)?;
    let mut destination = instance_path.clone();
    destination.extend(slot_path(node, name)?);
    let main = main_component(node)?;
    let (items, mark) = if let Some((component, index, replace)) = insert {
        let source_path = find_path(roots, component)?;
        let source = node_at(roots, &source_path)?;
        let source = if node_type(source) == "COMPONENT_SET" {
            children(source).first()?
        } else {
            source
        };
        let source_id = host_id(source).ok()?;
        let item = instantiate(source, &source_id, &format!("{instance}/slot/{step}"));
        let mut items = if replace {
            Vec::new()
        } else {
            children(node_at(roots, &destination)?).to_vec()
        };
        if index > items.len() {
            return None;
        }
        items.insert(index, item);
        (items, true)
    } else {
        let path = find_path(roots, &main)?;
        let mut source = instantiate(node_at(roots, &path)?, &main, instance);
        let mut source_path = vec![0];
        source_path.extend(slot_path(&source, name)?);
        let slot = node_at(std::slice::from_mut(&mut source), &source_path)?;
        (children(slot).to_vec(), false)
    };
    let destination = node_at(roots, &destination)?.as_object_mut()?;
    destination.remove("childCount");
    destination.insert("children".to_owned(), Value::Array(items));
    let groups = destination
        .entry("overrides")
        .or_insert(json!([]))
        .as_array_mut()?;
    groups.retain(|group| group != "slot");
    if mark {
        groups.push(json!("slot"));
    }
    if groups.is_empty() {
        destination.remove("overrides");
    }
    Some(())
}

/// Applies node plan steps to a snapshot copy with `FigCraft`'s documented
/// semantics for the commands this profile emits.
#[expect(
    clippy::too_many_lines,
    reason = "one match arm per emitted host command keeps the simulated semantics auditable"
)]
fn simulate(
    snapshot: &NodeSnapshot,
    steps: &[CommandStep],
    created: &[(usize, String)],
) -> Result<NodeSnapshot, AdapterError> {
    let mut roots = snapshot.roots.clone();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let placeholders: BTreeMap<usize, &str> = created
        .iter()
        .map(|(step, id)| (*step, id.as_str()))
        .collect();
    let fail = |step: usize| {
        AdapterError::ResultMismatch(format!("node simulation failed at step {step}"))
    };
    for (index, step) in steps.iter().enumerate() {
        let params = step.params.as_object().ok_or_else(|| fail(index))?;
        let ids: Vec<String> = params
            .get("ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|id| reference_id(id, &names))
            .collect::<Option<_>>()
            .ok_or_else(|| fail(index))?;
        match step.command.as_str() {
            "node.set" => {
                for id in &ids {
                    let path = find_path(&roots, id).ok_or_else(|| fail(index))?;
                    let tracked = instance_layer(&roots, &path);
                    let node = node_at(&mut roots, &path).ok_or_else(|| fail(index))?;
                    apply_props(node, params);
                    if let Some(root) = tracked {
                        track_overrides(node, params, root);
                    }
                }
            }
            "variable.bind" => {
                let field = params
                    .get("field")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                let variable = params.get("variable").cloned().unwrap_or(Value::Null);
                for id in &ids {
                    let path = find_path(&roots, id).ok_or_else(|| fail(index))?;
                    let node = node_at(&mut roots, &path).ok_or_else(|| fail(index))?;
                    rebind(node, field, &variable);
                }
            }
            "component.addProperty" | "component.deleteProperty" | "component.editProperty" => {
                let id = params
                    .get("id")
                    .and_then(|id| reference_id(id, &names))
                    .ok_or_else(|| fail(index))?;
                let name = params
                    .get("name")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                edit_property(&mut roots, &id, name, step.command.as_str(), params)
                    .ok_or_else(|| fail(index))?;
            }
            // Plans bind only layers that already show the default.
            "component.bindProperty" => {
                let id = params
                    .get("layer")
                    .and_then(|id| reference_id(id, &names))
                    .ok_or_else(|| fail(index))?;
                let field = params
                    .get("field")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                let property = params
                    .get("property")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                let path = find_path(&roots, &id).ok_or_else(|| fail(index))?;
                let layer = node_at(&mut roots, &path)
                    .and_then(Value::as_object_mut)
                    .ok_or_else(|| fail(index))?;
                let references = layer
                    .entry("propertyReferences")
                    .or_insert_with(|| json!({}))
                    .as_object_mut()
                    .ok_or_else(|| fail(index))?;
                if property.is_empty() {
                    references.remove(field);
                    if references.is_empty() {
                        layer.remove("propertyReferences");
                    }
                } else {
                    references.insert(field.to_owned(), json!(property));
                }
            }
            "component.resetOverride" => {
                let id = params
                    .get("id")
                    .and_then(|id| reference_id(id, &names))
                    .ok_or_else(|| fail(index))?;
                let group = params
                    .get("group")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                reset_override(&mut roots, &id, group).ok_or_else(|| fail(index))?;
            }
            "edit.delete" => {
                for id in &ids {
                    detach(&mut roots, id).ok_or_else(|| fail(index))?;
                }
            }
            "node.create" => {
                let placeholder =
                    (*placeholders.get(&index).ok_or_else(|| fail(index))?).to_owned();
                let kind = params
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                let mut node = json!({"id": placeholder, "type": kind.to_ascii_uppercase(), "sizing": {"horizontal": "fixed", "vertical": "fixed"}, "fills": []});
                if kind == "frame" {
                    node["children"] = json!([]);
                }
                if let Some(props) = params.get("props").and_then(Value::as_object) {
                    apply_props(&mut node, props);
                }
                match params.get("parent") {
                    Some(parent) => {
                        let parent = reference_id(parent, &names).ok_or_else(|| fail(index))?;
                        let path = find_path(&roots, &parent).ok_or_else(|| fail(index))?;
                        let parent = node_at(&mut roots, &path).ok_or_else(|| fail(index))?;
                        parent
                            .get_mut("children")
                            .and_then(Value::as_array_mut)
                            .ok_or_else(|| fail(index))?
                            .push(node);
                    }
                    None => roots.push(node),
                }
                if let Some(name) = &step.name {
                    names.insert(name.clone(), placeholder);
                }
            }
            "instance.create" => {
                let placeholder =
                    (*placeholders.get(&index).ok_or_else(|| fail(index))?).to_owned();
                let main_id = params
                    .get("component")
                    .and_then(|component| reference_id(component, &names))
                    .ok_or_else(|| fail(index))?;
                let path = find_path(&roots, &main_id).ok_or_else(|| fail(index))?;
                let mut main = node_at(&mut roots, &path)
                    .ok_or_else(|| fail(index))?
                    .clone();
                let mut main_id = main_id;
                let mut set_name = None;
                // A set instantiates its default (first) variant and names the
                // instance after the set.
                if node_type(&main) == "COMPONENT_SET" {
                    set_name = main.get("name").cloned();
                    main = children(&main)
                        .first()
                        .cloned()
                        .ok_or_else(|| fail(index))?;
                    main_id = host_id(&main).map_err(|_| fail(index))?;
                }
                let mut node = instantiate(&main, &main_id, &placeholder);
                if let Some(name) = set_name {
                    node["name"] = name;
                }
                match params.get("parent") {
                    Some(parent) => {
                        let parent = reference_id(parent, &names).ok_or_else(|| fail(index))?;
                        let path = find_path(&roots, &parent).ok_or_else(|| fail(index))?;
                        node_at(&mut roots, &path)
                            .and_then(|parent| parent.get_mut("children"))
                            .and_then(Value::as_array_mut)
                            .ok_or_else(|| fail(index))?
                            .push(node);
                    }
                    None => roots.push(node),
                }
                if let Some(name) = &step.name {
                    names.insert(name.clone(), placeholder);
                }
            }
            "instance.slotInsert" | "instance.resetSlot" => {
                let id = params
                    .get("id")
                    .and_then(|id| reference_id(id, &names))
                    .ok_or_else(|| fail(index))?;
                let slot = params
                    .get("slot")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                let component = params
                    .get("component")
                    .and_then(|component| reference_id(component, &names));
                let offset = params
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|index| usize::try_from(index).ok())
                    .unwrap_or_default();
                let replace = params.get("replace").and_then(Value::as_bool) == Some(true);
                if step.command == "instance.slotInsert" && component.is_none() {
                    return Err(fail(index));
                }
                simulate_slot(
                    &mut roots,
                    &id,
                    slot,
                    component
                        .as_deref()
                        .map(|component| (component, offset, replace)),
                    index,
                )
                .ok_or_else(|| fail(index))?;
            }
            "instance.setProperties" => {
                let properties = params
                    .get("properties")
                    .and_then(Value::as_object)
                    .ok_or_else(|| fail(index))?;
                for id in &ids {
                    switch_variant(&mut roots, id, properties).ok_or_else(|| fail(index))?;
                    let path = find_path(&roots, id).ok_or_else(|| fail(index))?;
                    let node = node_at(&mut roots, &path).ok_or_else(|| fail(index))?;
                    let variant: BTreeSet<String> = node
                        .get("mainComponentName")
                        .and_then(Value::as_str)
                        .and_then(variant_values)
                        .map(|values| values.into_iter().map(|(name, _)| name).collect())
                        .unwrap_or_default();
                    let values = node
                        .as_object_mut()
                        .ok_or_else(|| fail(index))?
                        .entry("componentProperties")
                        .or_insert_with(|| json!({}));
                    for (name, value) in properties {
                        if !variant.contains(name) {
                            values[name.as_str()] = value.clone();
                        }
                    }
                }
            }
            "node.reparent" => {
                let parent = params
                    .get("parent")
                    .and_then(|parent| reference_id(parent, &names))
                    .ok_or_else(|| fail(index))?;
                for id in &ids {
                    let node = detach(&mut roots, id).ok_or_else(|| fail(index))?;
                    let path = find_path(&roots, &parent).ok_or_else(|| fail(index))?;
                    node_at(&mut roots, &path)
                        .and_then(|parent| parent.get_mut("children"))
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| fail(index))?
                        .push(node);
                }
            }
            "node.reorder" => {
                let id = params
                    .get("id")
                    .and_then(|id| reference_id(id, &names))
                    .ok_or_else(|| fail(index))?;
                let target = params
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|index| usize::try_from(index).ok())
                    .ok_or_else(|| fail(index))?;
                let path = find_path(&roots, &id).ok_or_else(|| fail(index))?;
                let (last, parent_path) = path.split_last().ok_or_else(|| fail(index))?;
                let siblings = if parent_path.is_empty() {
                    &mut roots
                } else {
                    node_at(&mut roots, parent_path)
                        .and_then(|parent| parent.get_mut("children"))
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| fail(index))?
                };
                let node = siblings.remove(*last);
                let target = target.min(siblings.len());
                siblings.insert(target, node);
            }
            _ => return Err(fail(index)),
        }
    }
    Ok(NodeSnapshot { roots })
}

/// Applies a node plan to a snapshot copy, as a dry run.
///
/// # Errors
///
/// Rejects steps outside the commands this profile emits.
pub fn simulate_node_plan(
    snapshot: &NodeSnapshot,
    plan: &NodePlan,
) -> Result<NodeSnapshot, AdapterError> {
    simulate(&complete_snapshot(snapshot), &plan.steps, &plan.created)
}

/// Replaces placeholder ids with the layer ids returned by the applied steps.
///
/// # Errors
///
/// Rejects a result list that does not match the plan.
pub fn bind_node_results(
    plan: &NodePlan,
    results: &[Option<String>],
) -> Result<NodeCorrespondence, AdapterError> {
    if results.len() != plan.steps.len() {
        return Err(AdapterError::ResultMismatch(format!(
            "{} results for {} steps",
            results.len(),
            plan.steps.len()
        )));
    }
    let mut bound = plan.planned_correspondence.clone();
    for (step, placeholder) in &plan.created {
        let host = results[*step]
            .clone()
            .ok_or_else(|| AdapterError::ResultMismatch(format!("step {step} returned no id")))?;
        let entity = bound
            .nodes
            .remove(placeholder)
            .ok_or_else(|| AdapterError::ResultMismatch(format!("{placeholder} is not planned")))?;
        bound.nodes.insert(host, entity);
    }
    Ok(bound)
}
