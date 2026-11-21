//! Component parameters, variants, bindings and instance state (RFC 0018).
//!
//! A `Component` entity may carry a [`ComponentDefinition`]: typed
//! parameters and variants. A variant is a configuration of the enum
//! parameters whose overrides apply to the one definition tree. Entities in
//! the definition tree may bind a property to a parameter. An `Instance` of a
//! defined component carries parameter values and overrides addressed by
//! definition paths; [`expand_instances`] materializes it deterministically
//! for evaluation. Every field is omitted at its default, so documents that
//! use none of this keep their bytes; any use needs envelope version 5.

use super::{
    Color, CornerRadii, Diagnostic, DiagnosticSink as _, Document, Entity, EntityId, EntityKind,
    LayoutStyle, SizeIntent, Stroke, TextContent,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// First document envelope version that carries component definitions,
/// bindings and instance state.
pub const COMPONENT_SCHEMA_VERSION: u32 = 5;
pub const COMPONENT_COMPOSITION_SCHEMA_VERSION: u32 = 8;
pub const MAX_COMPONENT_PARAMETERS: usize = 64;
pub const MAX_ENUM_OPTIONS: usize = 256;
pub const MAX_COMPONENT_VARIANTS: usize = 256;
pub const MAX_OVERRIDES: usize = 1_024;
pub const MAX_PARAMETER_NAME_BYTES: usize = 256;
pub const MAX_SLOT_COMPONENTS: usize = 64;
/// Nesting bound for instances inside component definitions.
pub const MAX_INSTANCE_DEPTH: usize = 16;
/// Bound on entities created by one expansion.
pub const MAX_MATERIALIZED_ENTITIES: usize = 65_536;

/// Typed parameters and variants of a `Component` entity.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentDefinition {
    /// Ordered; names are unique.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<ComponentParameter>,
    /// Configurations of the enum parameters other than all defaults.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<ComponentVariant>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentParameter {
    pub name: String,
    pub kind: ParameterKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type")]
pub enum ParameterKind {
    Boolean {
        default: bool,
    },
    Text {
        default: String,
    },
    /// A variant axis: one of `options`.
    Enum {
        options: Vec<String>,
        default: String,
    },
    /// A component to instantiate (instance swap).
    Component {
        default: EntityId,
    },
    /// A container whose authored children can be replaced by component instances.
    Slot {
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        preferred: Vec<EntityId>,
    },
}

impl ParameterKind {
    #[must_use]
    pub fn default_value(&self) -> ParameterValue {
        match self {
            Self::Boolean { default } => ParameterValue::Boolean(*default),
            Self::Text { default } => ParameterValue::Text(default.clone()),
            Self::Enum { default, .. } => ParameterValue::Enum(default.clone()),
            Self::Component { default } => ParameterValue::Component(*default),
            Self::Slot { .. } => ParameterValue::Slot(Vec::new()),
        }
    }

    fn accepts(&self, value: &ParameterValue) -> bool {
        match (self, value) {
            (Self::Boolean { .. }, ParameterValue::Boolean(_))
            | (Self::Text { .. }, ParameterValue::Text(_))
            | (Self::Component { .. }, ParameterValue::Component(_))
            | (Self::Slot { .. }, ParameterValue::Slot(_)) => true,
            (Self::Enum { options, .. }, ParameterValue::Enum(option)) => options.contains(option),
            _ => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum ParameterValue {
    Boolean(bool),
    Text(String),
    Enum(String),
    Component(EntityId),
    /// Ordered, distinct component references; empty selects the slot default.
    Slot(Vec<EntityId>),
}

/// One configuration of every enum parameter and the overrides it applies.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentVariant {
    /// Enum parameter name to option; covers every enum parameter.
    pub values: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
    /// Container child of the component that holds this configuration's tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alternate_tree: Option<EntityId>,
}

impl ComponentDefinition {
    /// Immediate children used exclusively as configuration roots.
    pub fn alternate_trees(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.variants
            .iter()
            .filter_map(|variant| variant.alternate_tree)
    }
}

/// A property value applied to one entity of a definition tree.
///
/// `path` names one definition entity per component boundary: empty for the
/// instance or component root; `[d]` for a descendant `d` of the component;
/// `[n, d]` for a descendant `d` of the component of a nested instance `n`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub path: Vec<EntityId>,
    pub value: OverrideValue,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "property", content = "value")]
pub enum OverrideValue {
    Fill(Option<Color>),
    Visible(bool),
    Opacity(f64),
    Rotation(f64),
    CornerRadius(CornerRadii),
    Stroke(Option<Stroke>),
    ClipContent(bool),
    Width(SizeIntent),
    Height(SizeIntent),
    Layout(LayoutStyle),
    /// The whole text content and style of a text entity.
    Text(TextContent),
    /// The component of a nested instance (instance swap).
    Component(EntityId),
    /// Binds a property to a token, or unbinds it (RFC 0019). Within one
    /// override list, bindings apply after literal overrides.
    Binding {
        property: super::BoundProperty,
        token: Option<EntityId>,
    },
    /// A parameter value of a nested instance.
    Parameter {
        name: String,
        value: ParameterValue,
    },
}

impl OverrideValue {
    /// Stable property name, unique per override target.
    #[must_use]
    pub fn property(&self) -> std::borrow::Cow<'static, str> {
        use std::borrow::Cow::{Borrowed, Owned};
        Borrowed(match self {
            Self::Fill(_) => "fill",
            Self::Visible(_) => "visible",
            Self::Opacity(_) => "opacity",
            Self::Rotation(_) => "rotation",
            Self::CornerRadius(_) => "corner_radius",
            Self::Stroke(_) => "stroke",
            Self::ClipContent(_) => "clip_content",
            Self::Width(_) => "width",
            Self::Height(_) => "height",
            Self::Layout(_) => "layout",
            Self::Text(_) => "text",
            Self::Component(_) => "component",
            Self::Binding { property, .. } => super::binding_override_name(*property),
            Self::Parameter { name, .. } => return Owned(format!("parameter:{name}")),
        })
    }

    /// Token-bound properties (RFC 0019) this override replaces.
    #[must_use]
    pub const fn bound_properties(&self) -> &'static [super::BoundProperty] {
        use super::BoundProperty as Bound;
        match self {
            Self::Fill(_) => &[Bound::Fill],
            Self::Visible(_) => &[Bound::Visible],
            Self::Opacity(_) => &[Bound::Opacity],
            Self::CornerRadius(_) => &[Bound::CornerRadius],
            Self::Stroke(_) => &[Bound::StrokeColor, Bound::StrokeWidth],
            Self::Width(_) => &[Bound::Width],
            Self::Height(_) => &[Bound::Height],
            Self::Layout(_) => &[
                Bound::Gap,
                Bound::PaddingTop,
                Bound::PaddingRight,
                Bound::PaddingBottom,
                Bound::PaddingLeft,
            ],
            Self::Text(_) => &[
                Bound::TextColor,
                Bound::FontSize,
                Bound::LineHeight,
                Bound::LetterSpacing,
                Bound::TextContent,
            ],
            Self::Rotation(_)
            | Self::ClipContent(_)
            | Self::Component(_)
            | Self::Binding { .. }
            | Self::Parameter { .. } => &[],
        }
    }

    fn apply(&self, entity: &mut Entity) {
        for property in self.bound_properties() {
            entity.authored.token_bindings.remove(property);
        }
        let authored = &mut entity.authored;
        match self {
            Self::Fill(value) => authored.fill = *value,
            Self::Visible(value) => authored.visual.visible = *value,
            Self::Opacity(value) => authored.visual.opacity = *value,
            Self::Rotation(value) => authored.visual.rotation = *value,
            Self::CornerRadius(value) => authored.visual.corner_radius = *value,
            Self::Stroke(value) => authored.visual.stroke = *value,
            Self::ClipContent(value) => authored.visual.clip_content = *value,
            Self::Width(value) => authored.width = value.clone(),
            Self::Height(value) => authored.height = value.clone(),
            Self::Layout(value) => authored.layout = value.clone(),
            Self::Text(value) => authored.text = Some(value.clone()),
            Self::Component(value) => {
                if let EntityKind::Instance { component } = &mut entity.kind {
                    *component = *value;
                }
            }
            Self::Parameter { name, value } => {
                if matches!(entity.kind, EntityKind::Instance { .. }) {
                    entity
                        .authored
                        .instance
                        .get_or_insert_with(InstanceState::default)
                        .parameters
                        .insert(name.clone(), value.clone());
                }
            }
            Self::Binding { property, token } => match token {
                Some(token) => {
                    entity.authored.token_bindings.insert(*property, *token);
                }
                None => {
                    entity.authored.token_bindings.remove(property);
                }
            },
        }
    }

    /// Whether this override sets a token binding.
    #[must_use]
    pub const fn is_binding(&self) -> bool {
        matches!(self, Self::Binding { .. })
    }
}

/// A property of a definition entity that follows a parameter of the
/// nearest enclosing component.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BindingField {
    /// `visual.visible` follows a boolean parameter.
    Visible,
    /// `text.content` follows a text parameter.
    TextContent,
    /// A nested instance's component follows a component parameter.
    Component,
    /// A frame's content follows a slot parameter.
    Slot,
}

/// Parameter values and overrides of an `Instance` of a defined component.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceState {
    /// Values that differ from the parameter defaults.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parameters: BTreeMap<String, ParameterValue>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<Override>,
}

/// Whether `document` uses any RFC 0018 field.
#[must_use]
pub fn uses_components(document: &Document) -> bool {
    document.entities.values().any(|entity| {
        entity.authored.component.is_some()
            || !entity.authored.bindings.is_empty()
            || entity.authored.instance.is_some()
    })
}

/// The definition of the component `entity` instantiates, when it has one.
#[must_use]
pub fn instance_definition<'a>(
    document: &'a Document,
    entity: &Entity,
) -> Option<(EntityId, &'a ComponentDefinition)> {
    let EntityKind::Instance { component } = entity.kind else {
        return None;
    };
    let definition = document
        .entities
        .get(&component)?
        .authored
        .component
        .as_ref()?;
    Some((component, definition))
}

/// Parameter values of an instance: its state over the defaults.
#[must_use]
pub fn resolved_parameters(
    definition: &ComponentDefinition,
    state: Option<&InstanceState>,
) -> BTreeMap<String, ParameterValue> {
    definition
        .parameters
        .iter()
        .map(|parameter| {
            let value = state
                .and_then(|state| state.parameters.get(&parameter.name))
                .filter(|value| parameter.kind.accepts(value))
                .cloned()
                .unwrap_or_else(|| parameter.kind.default_value());
            (parameter.name.clone(), value)
        })
        .collect()
}

/// The variant whose configuration `values` select, or `None` for the
/// all-defaults base.
#[must_use]
pub fn selected_variant<'a>(
    definition: &'a ComponentDefinition,
    values: &BTreeMap<String, ParameterValue>,
) -> Option<&'a ComponentVariant> {
    definition.variants.iter().find(|variant| {
        variant
            .values
            .iter()
            .all(|(name, option)| values.get(name) == Some(&ParameterValue::Enum(option.clone())))
    })
}

fn enum_parameters(definition: &ComponentDefinition) -> BTreeMap<&str, (&[String], &str)> {
    definition
        .parameters
        .iter()
        .filter_map(|parameter| match &parameter.kind {
            ParameterKind::Enum { options, default } => Some((
                parameter.name.as_str(),
                (options.as_slice(), default.as_str()),
            )),
            _ => None,
        })
        .collect()
}

/// Whether the enum values select the base or a declared variant.
fn variant_exists(
    definition: &ComponentDefinition,
    values: &BTreeMap<String, ParameterValue>,
) -> bool {
    let enums = enum_parameters(definition);
    let base = enums.iter().all(|(name, (_, default))| {
        values.get(*name) == Some(&ParameterValue::Enum((*default).to_owned()))
    });
    base || selected_variant(definition, values).is_some()
}

fn descends(document: &Document, ancestor: EntityId, target: EntityId) -> bool {
    let alternate_trees = document
        .entities
        .get(&ancestor)
        .and_then(|root| root.authored.component.as_ref())
        .map(|definition| definition.alternate_trees().collect::<BTreeSet<_>>())
        .unwrap_or_default();
    let mut stack = vec![ancestor];
    let mut seen = BTreeSet::new();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(entity) = document.entities.get(&id) else {
            continue;
        };
        for child in &entity.children {
            if alternate_trees.contains(child) {
                continue;
            }
            if *child == target {
                return true;
            }
            stack.push(*child);
        }
    }
    false
}

/// The definition entity an override path addresses from `component`.
#[must_use]
pub fn resolve_override_target(
    document: &Document,
    component: EntityId,
    path: &[EntityId],
) -> Option<EntityId> {
    let mut current = component;
    let mut target = component;
    for (index, step) in path.iter().enumerate() {
        if !descends(document, current, *step) {
            return None;
        }
        target = *step;
        if index + 1 < path.len() {
            match document.entities.get(step)?.kind {
                EntityKind::Instance { component } => {
                    let state = document.entities.get(step)?.authored.instance.as_ref();
                    current = selected_tree(document, component, state);
                }
                _ => return None,
            }
        }
    }
    Some(target)
}

fn selected_tree(
    document: &Document,
    component: EntityId,
    state: Option<&InstanceState>,
) -> EntityId {
    document
        .entities
        .get(&component)
        .and_then(|entity| entity.authored.component.as_ref())
        .and_then(|definition| {
            selected_variant(definition, &resolved_parameters(definition, state))
        })
        .and_then(|variant| variant.alternate_tree)
        .unwrap_or(component)
}

fn override_key(item: &Override) -> (&[EntityId], std::borrow::Cow<'static, str>) {
    (&item.path, item.value.property())
}

/// Puts overrides in their canonical order: by path, then property.
pub fn sort_overrides(overrides: &mut [Override]) {
    overrides.sort_by(|left, right| override_key(left).cmp(&override_key(right)));
}

fn slot_components_valid(document: &Document, components: &[EntityId]) -> bool {
    components.len() <= MAX_SLOT_COMPONENTS
        && components.iter().collect::<BTreeSet<_>>().len() == components.len()
        && components.iter().all(|id| {
            document.entities.get(id).is_some_and(|entity| {
                entity.kind == EntityKind::Component && entity.authored.component.is_some()
            })
        })
}

fn parameter_references_valid(document: &Document, value: &ParameterValue) -> bool {
    match value {
        ParameterValue::Component(component) => document
            .entities
            .get(component)
            .is_some_and(|entity| entity.kind == EntityKind::Component),
        ParameterValue::Slot(components) => slot_components_valid(document, components),
        _ => true,
    }
}

fn override_fits(document: &Document, target: &Entity, value: &OverrideValue) -> bool {
    match value {
        OverrideValue::Text(_) => target.authored.text.is_some(),
        OverrideValue::Layout(layout) if !layout.stack.is_default() => {
            let mut diagnostics = Vec::new();
            layout.validate_stack(target.id, &mut diagnostics);
            diagnostics.is_empty()
        }
        OverrideValue::Stroke(Some(stroke)) if stroke.sides.is_some() => {
            let mut layer = Entity::new(target.id, target.kind.clone());
            layer.authored.visual.stroke = Some(*stroke);
            let mut diagnostics = Vec::new();
            super::validate_visual(&layer, &mut diagnostics);
            diagnostics.is_empty()
        }
        OverrideValue::Component(component) => {
            matches!(target.kind, EntityKind::Instance { .. })
                && document
                    .entities
                    .get(component)
                    .is_some_and(|entity| entity.kind == EntityKind::Component)
        }
        OverrideValue::Binding { token, .. } => {
            token.is_none_or(|token| document.tokens.contains_key(&token))
        }
        OverrideValue::Parameter { name, value } => instance_definition(document, target)
            .and_then(|(_, definition)| {
                definition
                    .parameters
                    .iter()
                    .find(|parameter| &parameter.name == name)
            })
            .is_some_and(|parameter| {
                parameter.kind.accepts(value) && parameter_references_valid(document, value)
            }),
        _ => true,
    }
}

fn validate_overrides(
    document: &Document,
    component: EntityId,
    overrides: &[Override],
    owner: EntityId,
    code: &str,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if overrides.len() > MAX_OVERRIDES {
        diagnostics.push_capped(Diagnostic::error(
            code,
            format!("more than {MAX_OVERRIDES} overrides"),
            Some(owner),
        ));
        return;
    }
    // One canonical encoding: ordered by path, then property, unrepeated.
    let ordered = overrides
        .windows(2)
        .all(|pair| override_key(&pair[0]) < override_key(&pair[1]));
    if !ordered {
        diagnostics.push_capped(Diagnostic::error(
            code,
            "overrides must be ordered by path, then property, and not repeat",
            Some(owner),
        ));
    }
    for item in overrides {
        let target = resolve_override_target(document, component, &item.path)
            .and_then(|target| document.entities.get(&target));
        let fits = target.is_some_and(|target| {
            override_fits(document, target, &item.value)
                && (!item.path.is_empty()
                    || !matches!(
                        item.value,
                        OverrideValue::Text(_) | OverrideValue::Component(_)
                    ))
        });
        if !fits {
            diagnostics.push_capped(Diagnostic::error(
                code,
                format!(
                    "override of {} at path {:?} does not address a fitting definition entity",
                    item.value.property(),
                    item.path
                ),
                Some(owner),
            ));
        }
    }
}

fn validate_parameters(
    document: &Document,
    id: EntityId,
    definition: &ComponentDefinition,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let invalid =
        |message: String| Diagnostic::error("COMPONENT_PARAMETER_INVALID", message, Some(id));
    if definition.parameters.len() > MAX_COMPONENT_PARAMETERS {
        diagnostics.push_capped(invalid(format!(
            "more than {MAX_COMPONENT_PARAMETERS} parameters"
        )));
    }
    let mut names = BTreeSet::new();
    for parameter in &definition.parameters {
        let name = &parameter.name;
        if name.is_empty() || name.len() > MAX_PARAMETER_NAME_BYTES || !names.insert(name) {
            diagnostics.push_capped(invalid(format!(
                "parameter name {name:?} is empty, too long or repeated"
            )));
        }
        match &parameter.kind {
            ParameterKind::Enum { options, default } => {
                let unique: BTreeSet<&String> = options.iter().collect();
                if options.is_empty()
                    || options.len() > MAX_ENUM_OPTIONS
                    || unique.len() != options.len()
                    || options.iter().any(String::is_empty)
                    || !options.contains(default)
                {
                    diagnostics.push_capped(invalid(format!(
                        "enum parameter {name:?} needs 1 to {MAX_ENUM_OPTIONS} distinct non-empty options including its default"
                    )));
                }
            }
            ParameterKind::Component { default } => {
                if document
                    .entities
                    .get(default)
                    .is_none_or(|entity| entity.kind != EntityKind::Component)
                {
                    diagnostics.push_capped(invalid(format!(
                        "component parameter {name:?} defaults to a non-component {default}"
                    )));
                }
            }
            ParameterKind::Slot { preferred } => {
                if !slot_components_valid(document, preferred) {
                    diagnostics.push_capped(invalid(format!(
                        "slot parameter {name:?} must prefer at most {MAX_SLOT_COMPONENTS} distinct defined components"
                    )));
                }
            }
            ParameterKind::Boolean { .. } | ParameterKind::Text { .. } => {}
        }
    }
}

fn validate_definition(
    document: &Document,
    entity: &Entity,
    definition: &ComponentDefinition,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let id = entity.id;
    validate_parameters(document, id, definition, diagnostics);
    let enums = enum_parameters(definition);
    if definition.variants.len() > MAX_COMPONENT_VARIANTS {
        diagnostics.push_capped(Diagnostic::error(
            "COMPONENT_VARIANT_INVALID",
            format!("more than {MAX_COMPONENT_VARIANTS} variants"),
            Some(id),
        ));
    }
    let mut combinations = BTreeSet::new();
    let mut alternate_trees = BTreeSet::new();
    for variant in &definition.variants {
        let covers = variant.values.len() == enums.len()
            && variant.values.iter().all(|(name, option)| {
                enums
                    .get(name.as_str())
                    .is_some_and(|(options, _)| options.contains(option))
            });
        let base = variant
            .values
            .iter()
            .all(|(name, option)| enums.get(name.as_str()).is_some_and(|(_, d)| d == option));
        if !covers || base || !combinations.insert(&variant.values) {
            diagnostics.push_capped(Diagnostic::error(
                "COMPONENT_VARIANT_INVALID",
                format!(
                    "variant {:?} must set every enum parameter to a valid option, differ from the defaults and be unique",
                    variant.values
                ),
                Some(id),
            ));
        }
        if let Some(tree) = variant.alternate_tree
            && (!alternate_trees.insert(tree)
                || !entity.children.contains(&tree)
                || !document.entities.get(&tree).is_some_and(|branch| {
                    branch.kind == EntityKind::Container && branch.authored.bindings.is_empty()
                }))
        {
            diagnostics.push_capped(Diagnostic::error(
                "COMPONENT_VARIANT_INVALID",
                "a variant tree must be a distinct, unbound container child of its component",
                Some(id),
            ));
        }
        validate_overrides(
            document,
            variant.alternate_tree.unwrap_or(id),
            &variant.overrides,
            id,
            "COMPONENT_OVERRIDE_INVALID",
            diagnostics,
        );
    }
    validate_slot_targets(document, entity, definition, &alternate_trees, diagnostics);
    let mut stack = entity.children.clone();
    let mut seen = BTreeSet::new();
    while let Some(child) = stack.pop() {
        if !seen.insert(child) {
            continue;
        }
        if let Some(descendant) = document.entities.get(&child) {
            if descendant.kind == EntityKind::Component {
                diagnostics.push_capped(Diagnostic::error(
                    "COMPONENT_NESTED_DEFINITION",
                    format!("component {child} is inside the definition of {id}"),
                    Some(child),
                ));
            }
            stack.extend(descendant.children.iter().copied());
        }
    }
}

fn validate_slot_targets(
    document: &Document,
    component: &Entity,
    definition: &ComponentDefinition,
    alternate_trees: &BTreeSet<EntityId>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let slots: BTreeSet<_> = definition
        .parameters
        .iter()
        .filter(|parameter| matches!(parameter.kind, ParameterKind::Slot { .. }))
        .map(|parameter| parameter.name.as_str())
        .collect();
    if slots.is_empty() {
        return;
    }
    for root in std::iter::once(component.id).chain(alternate_trees.iter().copied()) {
        let mut pending = vec![root];
        let mut seen = BTreeSet::new();
        let mut bound = BTreeSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            if let Some(entity) = document.entities.get(&id) {
                if let Some(name) = entity.authored.bindings.get(&BindingField::Slot)
                    && !bound.insert(name.as_str())
                {
                    diagnostics.push_capped(Diagnostic::error(
                        "COMPONENT_BINDING_INVALID",
                        format!("slot {name:?} has multiple targets in tree {root}"),
                        Some(id),
                    ));
                }
                pending.extend(
                    entity
                        .children
                        .iter()
                        .copied()
                        .filter(|child| !alternate_trees.contains(child)),
                );
            }
        }
        if bound != slots {
            diagnostics.push_capped(Diagnostic::error(
                "COMPONENT_BINDING_INVALID",
                format!("each slot must have one target in tree {root}"),
                Some(component.id),
            ));
        }
    }
}

fn validate_instance(
    document: &Document,
    entity: &Entity,
    component: EntityId,
    definition: &ComponentDefinition,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let id = entity.id;
    if !entity.children.is_empty() {
        diagnostics.push_capped(Diagnostic::error(
            "INSTANCE_CHILDREN_AUTHORED",
            format!("instance {id} of a defined component has authored children"),
            Some(id),
        ));
    }
    let authored = &entity.authored;
    if authored.fill.is_some()
        || authored.text.is_some()
        || authored.image.is_some()
        || authored.layout != LayoutStyle::default()
        || !authored.visual.is_default()
        || !authored.values.is_empty()
        || !authored.responsive.is_empty()
    {
        diagnostics.push_capped(Diagnostic::error(
            "INSTANCE_APPEARANCE_AUTHORED",
            format!(
                "instance {id} authors appearance; its appearance comes from its component and root overrides"
            ),
            Some(id),
        ));
    }
    let Some(state) = &authored.instance else {
        return;
    };
    for (name, value) in &state.parameters {
        let parameter = definition
            .parameters
            .iter()
            .find(|parameter| &parameter.name == name);
        let valid = parameter.is_some_and(|parameter| {
            parameter.kind.accepts(value) && parameter.kind.default_value() != *value
        }) && parameter_references_valid(document, value);
        if !valid {
            diagnostics.push_capped(Diagnostic::error(
                "INSTANCE_PARAMETER_INVALID",
                format!(
                    "instance value for {name:?} is unknown, mistyped, not an option or equal to the default"
                ),
                Some(id),
            ));
        }
    }
    if !variant_exists(definition, &resolved_parameters(definition, Some(state))) {
        diagnostics.push_capped(Diagnostic::error(
            "INSTANCE_VARIANT_MISSING",
            format!("instance {id} selects a variant configuration its component does not declare"),
            Some(id),
        ));
    }
    validate_overrides(
        document,
        selected_tree(document, component, Some(state)),
        &state.overrides,
        id,
        "INSTANCE_OVERRIDE_INVALID",
        diagnostics,
    );
}

fn validate_bindings(
    document: &Document,
    entity: &Entity,
    parents: &BTreeMap<EntityId, EntityId>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut ancestor = parents.get(&entity.id).copied();
    let mut owner = None;
    let mut steps = 0;
    while let Some(id) = ancestor {
        steps += 1;
        if steps > 4_096 {
            break;
        }
        match document.entities.get(&id) {
            Some(candidate) if candidate.kind == EntityKind::Component => {
                owner = candidate.authored.component.as_ref();
                break;
            }
            _ => ancestor = parents.get(&id).copied(),
        }
    }
    for (field, name) in &entity.authored.bindings {
        let parameter = owner.and_then(|definition| {
            definition
                .parameters
                .iter()
                .find(|parameter| &parameter.name == name)
        });
        let valid = parameter.is_some_and(|parameter| match field {
            BindingField::Visible => matches!(parameter.kind, ParameterKind::Boolean { .. }),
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
                    && entity.kind == EntityKind::Container
            }
        });
        if !valid {
            diagnostics.push_capped(Diagnostic::error(
                "COMPONENT_BINDING_INVALID",
                format!(
                    "binding {field:?} to {name:?} needs a matching parameter of an enclosing defined component"
                ),
                Some(entity.id),
            ));
        }
    }
}

/// Validates RFC 0018 fields, component recursion and every expansion.
pub(super) fn validate_components(document: &Document, diagnostics: &mut Vec<Diagnostic>) {
    if !uses_components(document) {
        return;
    }
    let mut parents = BTreeMap::new();
    for entity in document.entities.values() {
        for child in &entity.children {
            parents.insert(*child, entity.id);
        }
    }
    let before = error_count(diagnostics);
    for entity in document.entities.values() {
        if entity.authored.component.is_some() && entity.kind != EntityKind::Component {
            diagnostics.push_capped(Diagnostic::error(
                "COMPONENT_DEFINITION_MISPLACED",
                format!(
                    "{} carries a component definition but is not a component",
                    entity.id
                ),
                Some(entity.id),
            ));
        }
        if entity.authored.instance.is_some() && !matches!(entity.kind, EntityKind::Instance { .. })
        {
            diagnostics.push_capped(Diagnostic::error(
                "INSTANCE_STATE_MISPLACED",
                format!(
                    "{} carries instance state but is not an instance",
                    entity.id
                ),
                Some(entity.id),
            ));
        }
        if let (EntityKind::Component, Some(definition)) =
            (&entity.kind, &entity.authored.component)
        {
            validate_definition(document, entity, definition, diagnostics);
        }
        if let Some((component, definition)) = instance_definition(document, entity) {
            validate_instance(document, entity, component, definition, diagnostics);
        }
        if !entity.authored.bindings.is_empty() {
            validate_bindings(document, entity, &parents, diagnostics);
        }
    }
    for entity in document.entities.values() {
        if entity.authored.component.is_some() && component_cycle(document, entity.id) {
            diagnostics.push_capped(Diagnostic::error(
                "COMPONENT_CYCLE",
                format!("component {} instantiates itself", entity.id),
                Some(entity.id),
            ));
        }
    }
    if error_count(diagnostics) != before {
        return;
    }
    match expand_instances(document) {
        Err(error) => diagnostics.push_capped(Diagnostic::error(
            "INSTANCE_EXPANSION_FAILED",
            error.to_string(),
            Some(error.instance),
        )),
        Ok(expansion) => {
            let mut found = Vec::new();
            for (id, (instance, _)) in &expansion.origins {
                if let Some(entity) = expansion.document.entities.get(id) {
                    entity.authored.layout.validate_stack(entity.id, &mut found);
                    super::validate_visual(entity, &mut found);
                    super::validate_text_style(entity, &mut found);
                    for diagnostic in found.drain(..) {
                        if diagnostic.severity == super::Severity::Error {
                            diagnostics.push_capped(Diagnostic::error(
                                &diagnostic.code,
                                format!("materialized: {}", diagnostic.message),
                                Some(*instance),
                            ));
                        }
                    }
                }
            }
        }
    }
}

fn error_count(diagnostics: &[Diagnostic]) -> usize {
    diagnostics
        .iter()
        .filter(|diagnostic| diagnostic.severity == super::Severity::Error)
        .count()
}

/// Whether instantiating `component` reaches `component` again, through
/// instances in definitions or component parameter defaults and values.
fn component_cycle(document: &Document, component: EntityId) -> bool {
    let mut stack = vec![(component, 0_usize)];
    let mut expanded = BTreeSet::new();
    while let Some((current, depth)) = stack.pop() {
        if depth > MAX_INSTANCE_DEPTH {
            return true;
        }
        let Some(entity) = document.entities.get(&current) else {
            continue;
        };
        let mut reached = Vec::new();
        if let Some(definition) = &entity.authored.component {
            for parameter in &definition.parameters {
                if let ParameterKind::Component { default } = parameter.kind {
                    reached.push(default);
                }
            }
        }
        let mut tree = entity.children.clone();
        let mut seen = BTreeSet::new();
        while let Some(id) = tree.pop() {
            if !seen.insert(id) {
                continue;
            }
            let Some(item) = document.entities.get(&id) else {
                continue;
            };
            if let EntityKind::Instance { component } = item.kind {
                reached.push(component);
                if let Some(state) = &item.authored.instance {
                    for value in state.parameters.values() {
                        match value {
                            ParameterValue::Component(component) => reached.push(*component),
                            ParameterValue::Slot(slots) => reached.extend(slots),
                            _ => {}
                        }
                    }
                    reached.extend(state.overrides.iter().filter_map(|item| match item.value {
                        OverrideValue::Component(component) => Some(component),
                        _ => None,
                    }));
                }
            }
            tree.extend(item.children.iter().copied());
        }
        for next in reached {
            if next == component {
                return true;
            }
            if expanded.insert((next, depth + 1)) {
                stack.push((next, depth + 1));
            }
        }
    }
    false
}

pub(super) fn uses_component_composition(document: &Document) -> bool {
    document.entities.values().any(|entity| {
        entity
            .authored
            .component
            .as_ref()
            .is_some_and(|definition| {
                definition.alternate_trees().next().is_some()
                    || definition
                        .parameters
                        .iter()
                        .any(|parameter| matches!(parameter.kind, ParameterKind::Slot { .. }))
            })
    })
}

pub(super) fn uses_extended_geometry(document: &Document) -> bool {
    let uses = |overrides: &[Override]| {
        overrides.iter().any(|item| match &item.value {
            OverrideValue::Layout(layout) => !layout.stack.is_default(),
            OverrideValue::Stroke(Some(stroke)) => stroke.sides.is_some(),
            _ => false,
        })
    };
    document.entities.values().any(|entity| {
        let authored = &entity.authored;
        !authored.layout.stack.is_default()
            || authored
                .visual
                .stroke
                .is_some_and(|stroke| stroke.sides.is_some())
            || authored
                .instance
                .as_ref()
                .is_some_and(|state| uses(&state.overrides))
            || authored.component.as_ref().is_some_and(|definition| {
                definition
                    .variants
                    .iter()
                    .any(|variant| uses(&variant.overrides))
            })
    })
}

/// Instances expanded for evaluation.
#[derive(Clone, Debug, PartialEq)]
pub struct Expansion {
    /// The document with every instance of a defined component given its
    /// materialized subtree.
    pub document: Document,
    /// Materialized entity to (top-level instance, definition path).
    pub origins: BTreeMap<EntityId, (EntityId, Vec<EntityId>)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExpansionError {
    pub instance: EntityId,
    pub reason: String,
}

impl std::fmt::Display for ExpansionError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "instance {}: {}", self.instance, self.reason)
    }
}

impl std::error::Error for ExpansionError {}

/// Deterministic id of a materialized entity (`nuif-materialize-id-0`):
/// 128-bit FNV-1a over a domain tag, the top-level instance id and the
/// definition path.
#[must_use]
pub fn materialized_id(instance: EntityId, path: &[EntityId]) -> EntityId {
    const OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
    const PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;
    let mut hash = OFFSET;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash ^= u128::from(*byte);
            hash = hash.wrapping_mul(PRIME);
        }
    };
    feed(b"nuif-materialize-id-0");
    feed(&instance.0.to_be_bytes());
    for step in path {
        feed(&step.0.to_be_bytes());
    }
    EntityId::new(hash.max(1))
}

struct Expander<'a> {
    document: &'a Document,
    output: Document,
    origins: BTreeMap<EntityId, (EntityId, Vec<EntityId>)>,
    top: EntityId,
    created: usize,
}

impl Expander<'_> {
    fn fail(&self, reason: impl Into<String>) -> ExpansionError {
        ExpansionError {
            instance: self.top,
            reason: reason.into(),
        }
    }

    /// Materializes an instance root `root` of `component`.
    fn instance(
        &mut self,
        root: &Entity,
        component: EntityId,
        state: &InstanceState,
        outer: &[Override],
        boundary: &[EntityId],
    ) -> Result<(), ExpansionError> {
        if boundary.len() > MAX_INSTANCE_DEPTH {
            return Err(self.fail("instances nest too deeply"));
        }
        let document = self.document;
        let definition_entity = document
            .entities
            .get(&component)
            .ok_or_else(|| self.fail(format!("component {component} is missing")))?;
        let definition = definition_entity
            .authored
            .component
            .as_ref()
            .ok_or_else(|| self.fail(format!("component {component} has no definition")))?;
        let values = resolved_parameters(definition, Some(state));
        let variant = selected_variant(definition, &values);
        let tree = variant
            .and_then(|variant| variant.alternate_tree)
            .unwrap_or(component);
        let source = document
            .entities
            .get(&tree)
            .ok_or_else(|| self.fail(format!("alternate tree {tree} is missing")))?;
        let layers = [
            variant.map_or(&[][..], |variant| variant.overrides.as_slice()),
            state.overrides.as_slice(),
            outer,
        ];

        let mut materialized = source.clone();
        materialized.id = root.id;
        materialized.name.clone_from(&root.name);
        materialized.kind = EntityKind::Instance { component };
        materialized.authored.component = None;
        materialized.authored.instance = None;
        materialized.authored.bindings.clear();
        for layer in layers {
            for binding in [false, true] {
                for item in layer.iter().filter(|item| {
                    item.path.is_empty()
                        && item.value.is_binding() == binding
                        && !matches!(item.value, OverrideValue::Parameter { .. })
                }) {
                    item.value.apply(&mut materialized);
                }
            }
        }
        let placement = &root.authored;
        materialized.authored.position = placement.position;
        materialized.authored.width = placement.width.clone();
        materialized.authored.height = placement.height.clone();
        materialized.authored.grid_placement = placement.grid_placement;
        materialized.children = Vec::new();
        let inactive: BTreeSet<_> = definition.alternate_trees().collect();
        for child in source
            .children
            .iter()
            .filter(|child| !inactive.contains(child))
        {
            let id = self.node(*child, &values, &layers, boundary)?;
            materialized.children.push(id);
        }
        self.output.entities.insert(root.id, materialized);
        Ok(())
    }

    fn bind(
        source: &Entity,
        entity: &mut Entity,
        values: &BTreeMap<String, ParameterValue>,
        forwarded: &mut Vec<Override>,
    ) {
        for (field, name) in &source.authored.bindings {
            match (field, values.get(name)) {
                (BindingField::Visible, Some(ParameterValue::Boolean(value))) => {
                    entity.authored.visual.visible = *value;
                    entity
                        .authored
                        .token_bindings
                        .remove(&super::BoundProperty::Visible);
                    forwarded.push(Override {
                        path: Vec::new(),
                        value: OverrideValue::Visible(*value),
                    });
                }
                (BindingField::TextContent, Some(ParameterValue::Text(value))) => {
                    if let Some(text) = &mut entity.authored.text {
                        text.content.clone_from(value);
                    }
                    entity
                        .authored
                        .token_bindings
                        .remove(&super::BoundProperty::TextContent);
                }
                (BindingField::Component, Some(ParameterValue::Component(value))) => {
                    if let EntityKind::Instance { component } = &mut entity.kind {
                        *component = *value;
                    }
                }
                _ => {}
            }
        }
    }

    fn slot_instance(
        &mut self,
        component: EntityId,
        slot: &[EntityId],
    ) -> Result<EntityId, ExpansionError> {
        self.created += 1;
        if self.created > MAX_MATERIALIZED_ENTITIES {
            return Err(self.fail("slot expansion exceeds the materialized entity budget"));
        }
        let mut path = slot.to_vec();
        path.push(component);
        let id = materialized_id(self.top, &path);
        if self.output.entities.contains_key(&id) {
            return Err(self.fail(format!("materialized slot item id {id} collides")));
        }
        let definition = self
            .document
            .entities
            .get(&component)
            .ok_or_else(|| self.fail(format!("slot component {component} is missing")))?;
        let mut root = Entity::new(id, EntityKind::Instance { component });
        root.name.clone_from(&definition.name);
        root.authored.width = definition.authored.width.clone();
        root.authored.height = definition.authored.height.clone();
        self.instance(&root, component, &InstanceState::default(), &[], &path)?;
        self.origins.insert(id, (self.top, path));
        Ok(id)
    }

    fn node(
        &mut self,
        definition: EntityId,
        values: &BTreeMap<String, ParameterValue>,
        layers: &[&[Override]; 3],
        boundary: &[EntityId],
    ) -> Result<EntityId, ExpansionError> {
        self.created += 1;
        if self.created > MAX_MATERIALIZED_ENTITIES {
            return Err(self.fail(format!(
                "expansion creates more than {MAX_MATERIALIZED_ENTITIES} entities"
            )));
        }
        let document = self.document;
        let source = document
            .entities
            .get(&definition)
            .ok_or_else(|| self.fail(format!("definition entity {definition} is missing")))?;
        let mut path = boundary.to_vec();
        path.push(definition);
        let id = materialized_id(self.top, &path);
        if document.entities.contains_key(&id) || self.output.entities.contains_key(&id) {
            return Err(self.fail(format!("materialized id {id} collides")));
        }
        let mut entity = source.clone();
        entity.id = id;
        entity.authored.bindings.clear();
        // Layers in precedence order: variant overrides, bindings, the
        // instance's overrides, then outer overrides. For a nested instance,
        // overrides of the instance itself and its visibility binding are also
        // forwarded as root overrides, since its appearance comes from its
        // component; deeper paths are forwarded with this step removed.
        let mut forwarded = Vec::new();
        for (index, layer) in layers.iter().enumerate() {
            if index == 1 {
                Self::bind(source, &mut entity, values, &mut forwarded);
            }
            let ordered = layer
                .iter()
                .filter(|item| !item.value.is_binding())
                .chain(layer.iter().filter(|item| item.value.is_binding()));
            for item in ordered {
                match item.path.split_first() {
                    Some((first, [])) if *first == definition => {
                        item.value.apply(&mut entity);
                        forwarded.push(Override {
                            path: Vec::new(),
                            value: item.value.clone(),
                        });
                    }
                    Some((first, rest)) if *first == definition => forwarded.push(Override {
                        path: rest.to_vec(),
                        value: item.value.clone(),
                    }),
                    _ => {}
                }
            }
        }
        self.origins.insert(id, (self.top, path.clone()));
        if let EntityKind::Instance { component } = entity.kind
            && document
                .entities
                .get(&component)
                .is_some_and(|target| target.authored.component.is_some())
        {
            // Parameter overrides have been merged into the copy's state.
            let state = entity.authored.instance.clone().unwrap_or_default();
            entity.authored.instance = None;
            return self
                .instance(&entity, component, &state, &forwarded, &path)
                .map(|()| id);
        }
        let slot_components = source
            .authored
            .bindings
            .get(&BindingField::Slot)
            .and_then(|name| values.get(name))
            .and_then(|value| match value {
                ParameterValue::Slot(components) if !components.is_empty() => Some(components),
                _ => None,
            });
        entity.children = if let Some(components) = slot_components {
            components
                .iter()
                .map(|component| self.slot_instance(*component, &path))
                .collect::<Result<_, _>>()?
        } else {
            source
                .children
                .iter()
                .map(|child| self.node(*child, values, layers, boundary))
                .collect::<Result<_, _>>()?
        };
        self.output.entities.insert(id, entity);
        Ok(id)
    }
}

/// Materializes every instance of a defined component for evaluation.
///
/// Precedence, lowest first: the definition entity, the selected variant's
/// overrides, parameter bindings, the instance's overrides, then overrides
/// forwarded from enclosing instances. The root takes its component's
/// properties and the instance's position, size and grid placement.
/// Instances of components without a definition are unchanged.
///
/// # Errors
///
/// Rejects missing references, nesting deeper than [`MAX_INSTANCE_DEPTH`],
/// expansions above [`MAX_MATERIALIZED_ENTITIES`] and id collisions.
pub fn expand_instances(document: &Document) -> Result<Expansion, ExpansionError> {
    let mut expander = Expander {
        document,
        output: document.clone(),
        origins: BTreeMap::new(),
        top: EntityId::new(0),
        created: 0,
    };
    if !uses_components(document) {
        return Ok(Expansion {
            document: expander.output,
            origins: expander.origins,
        });
    }
    // Instances inside definitions also expand in place, so a definition
    // shown on the canvas shows its nested instances; enclosing instances
    // materialize their own copies.
    for entity in document.entities.values() {
        let Some((component, _)) = instance_definition(document, entity) else {
            continue;
        };
        expander.top = entity.id;
        let state = entity.authored.instance.clone().unwrap_or_default();
        expander.instance(entity, component, &state, &[], &[])?;
    }
    // Alternate roots are authored children but only reachable in evaluation
    // through a selected configuration's materialized instance.
    for entity in expander.output.entities.values_mut() {
        if let Some(definition) = &entity.authored.component {
            let inactive: BTreeSet<_> = definition.alternate_trees().collect();
            entity.children.retain(|child| !inactive.contains(child));
        }
    }
    // Materialized entities resolve their token bindings in their own modes.
    expander.output.refresh_token_bindings();
    Ok(Expansion {
        document: expander.output,
        origins: expander.origins,
    })
}
