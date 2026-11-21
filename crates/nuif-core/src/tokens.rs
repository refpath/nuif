//! Typed token collections, ordered modes and mode selection (RFC 0015).
//!
//! A token that belongs to a collection keeps its default-mode value in
//! [`Token::value`]; values for the other modes live in the collection. A
//! missing mode value means the token has its default-mode value in that mode.
//! Aliases use [`PropertyValue::Token`].

use super::{
    Diagnostic, DiagnosticSink, Document, EntityId, PropertyValue, ResourceLimitExceeded,
    ResourceLimits, ResourceUsage, add_count, add_string, check_limit, inspect_property_value,
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

/// Highest document envelope schema version this implementation reads (RFC 0014).
pub const MAX_DOCUMENT_SCHEMA_VERSION: u32 = super::COMPONENT_COMPOSITION_SCHEMA_VERSION;

/// First document envelope version that carries token collections or mode selections.
pub const TOKEN_COLLECTIONS_SCHEMA_VERSION: u32 = 2;

/// Maximum token collections in one `nuif-tokens-modes-0` document.
pub const PROFILE0_MAX_TOKEN_COLLECTIONS: usize = 256;

/// Maximum ordered modes in one token collection.
pub const PROFILE0_MAX_TOKEN_MODES: usize = 64;

/// Maximum alias hops from a token to a literal value.
pub const PROFILE0_MAX_TOKEN_ALIAS_DEPTH: usize = 32;

/// Maximum entity-to-collection mode selections in one document.
pub const PROFILE0_MAX_TOKEN_MODE_SELECTIONS: usize = 8_192;

/// Value type of a token that belongs to a collection.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenType {
    /// `{space: "srgb", r, g, b, a}` with real components in `[0, 1]`.
    Color,
    /// A finite real length in CSS pixels.
    Dimension,
    /// A finite real number.
    Number,
    String,
    Boolean,
}

/// One named mode of a token collection.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenMode {
    pub id: EntityId,
    pub name: String,
}

/// Collection membership, type and non-default mode values of one token.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CollectionToken {
    pub token_type: TokenType,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mode_values: BTreeMap<EntityId, PropertyValue>,
}

/// An ordered set of modes shared by its member tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TokenCollection {
    pub id: EntityId,
    pub name: String,
    pub modes: Vec<TokenMode>,
    pub default_mode: EntityId,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tokens: BTreeMap<EntityId, CollectionToken>,
}

impl TokenCollection {
    #[must_use]
    pub fn has_mode(&self, mode: EntityId) -> bool {
        self.modes.iter().any(|candidate| candidate.id == mode)
    }
}

/// Builds the canonical sRGB colour value used by [`TokenType::Color`].
#[must_use]
pub fn srgb_color_value(r: f64, g: f64, b: f64, a: f64) -> PropertyValue {
    PropertyValue::Object(BTreeMap::from([
        ("a".to_owned(), PropertyValue::Real(a)),
        ("b".to_owned(), PropertyValue::Real(b)),
        ("g".to_owned(), PropertyValue::Real(g)),
        ("r".to_owned(), PropertyValue::Real(r)),
        ("space".to_owned(), PropertyValue::String("srgb".to_owned())),
    ]))
}

/// Reads `[r, g, b, a]` from a canonical sRGB colour value.
#[must_use]
pub fn srgb_color_components(value: &PropertyValue) -> Option<[f64; 4]> {
    let PropertyValue::Object(fields) = value else {
        return None;
    };
    if fields.len() != 5 || fields.get("space") != Some(&PropertyValue::String("srgb".to_owned())) {
        return None;
    }
    let component = |name: &str| match fields.get(name) {
        Some(PropertyValue::Real(value)) if value.is_finite() && (0.0..=1.0).contains(value) => {
            Some(*value)
        }
        _ => None,
    };
    Some([
        component("r")?,
        component("g")?,
        component("b")?,
        component("a")?,
    ])
}

/// Returns whether a literal (non-alias) value has the given token type.
#[must_use]
pub fn literal_matches_type(token_type: TokenType, value: &PropertyValue) -> bool {
    match token_type {
        TokenType::Color => srgb_color_components(value).is_some(),
        TokenType::Dimension | TokenType::Number => {
            matches!(value, PropertyValue::Real(real) if real.is_finite())
        }
        TokenType::String => matches!(value, PropertyValue::String(_)),
        TokenType::Boolean => matches!(value, PropertyValue::Boolean(_)),
    }
}

/// The lowest document envelope version able to represent `document` (RFC 0014).
#[must_use]
pub fn required_schema_version(document: &Document) -> u32 {
    if super::component::uses_component_composition(document) {
        super::COMPONENT_COMPOSITION_SCHEMA_VERSION
    } else if super::component::uses_extended_geometry(document) {
        super::EXTENDED_GEOMETRY_SCHEMA_VERSION
    } else if super::uses_token_bindings(document) {
        super::TOKEN_BINDING_SCHEMA_VERSION
    } else if super::uses_components(document) {
        super::COMPONENT_SCHEMA_VERSION
    } else if super::uses_text_style(document) {
        super::TEXT_STYLE_SCHEMA_VERSION
    } else if super::uses_visual_properties(document) {
        super::VISUAL_PROPERTIES_SCHEMA_VERSION
    } else if document.token_collections.is_empty() && document.token_mode_selections.is_empty() {
        super::CURRENT_SCHEMA_VERSION
    } else {
        TOKEN_COLLECTIONS_SCHEMA_VERSION
    }
}

impl Document {
    /// Sets the envelope version to the minimum that represents this document.
    pub fn normalize_schema_version(&mut self) {
        self.schema_version = required_schema_version(self);
    }

    /// Removes non-default mode values equal to the token's default-mode
    /// value. Resolution is unchanged; adapters compare documents in this form.
    pub fn collapse_redundant_mode_values(&mut self) {
        let defaults: BTreeMap<EntityId, PropertyValue> = self
            .tokens
            .iter()
            .map(|(id, token)| (*id, token.value.clone()))
            .collect();
        for collection in self.token_collections.values_mut() {
            for (token, member) in &mut collection.tokens {
                if let Some(default) = defaults.get(token) {
                    member.mode_values.retain(|_, value| value != default);
                }
            }
        }
    }

    /// Returns the collection that contains `token`, if any.
    #[must_use]
    pub fn token_collection_of(&self, token: EntityId) -> Option<&TokenCollection> {
        self.token_collections
            .values()
            .find(|collection| collection.tokens.contains_key(&token))
    }

    /// Mode selected for `collection` at `entity`: the nearest ancestor-or-self
    /// selection, else the collection default.
    #[must_use]
    pub fn effective_token_mode(&self, entity: EntityId, collection: EntityId) -> Option<EntityId> {
        let default_mode = self.token_collections.get(&collection)?.default_mode;
        let mut current = Some(entity);
        let mut hops = 0_usize;
        while let Some(id) = current {
            if let Some(mode) = self
                .token_mode_selections
                .get(&id)
                .and_then(|selections| selections.get(&collection))
            {
                return Some(*mode);
            }
            hops += 1;
            if hops > self.entities.len() {
                break;
            }
            current = self.parent_of(id);
        }
        Some(default_mode)
    }
}

/// Failure to resolve a token to a literal value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TokenResolveError {
    Missing(EntityId),
    AliasDepth(EntityId),
}

impl fmt::Display for TokenResolveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(token) => write!(formatter, "token {token} does not exist"),
            Self::AliasDepth(token) => write!(
                formatter,
                "alias chain from token {token} exceeds {PROFILE0_MAX_TOKEN_ALIAS_DEPTH} hops"
            ),
        }
    }
}

impl std::error::Error for TokenResolveError {}

/// Resolves `token` to a literal value. `modes` maps collection ids to the
/// selected mode; collections absent from `modes` use their default mode.
///
/// # Errors
///
/// Returns an error for a missing token or an alias chain longer than
/// [`PROFILE0_MAX_TOKEN_ALIAS_DEPTH`].
pub fn resolve_token_value<'a>(
    document: &'a Document,
    token: EntityId,
    modes: &BTreeMap<EntityId, EntityId>,
) -> Result<&'a PropertyValue, TokenResolveError> {
    let mut current = token;
    for _ in 0..=PROFILE0_MAX_TOKEN_ALIAS_DEPTH {
        let value = token_value_in_mode(document, current, modes)?;
        match value {
            PropertyValue::Token(target) => current = *target,
            literal => return Ok(literal),
        }
    }
    Err(TokenResolveError::AliasDepth(token))
}

fn token_value_in_mode<'a>(
    document: &'a Document,
    token: EntityId,
    modes: &BTreeMap<EntityId, EntityId>,
) -> Result<&'a PropertyValue, TokenResolveError> {
    let base = document
        .tokens
        .get(&token)
        .ok_or(TokenResolveError::Missing(token))?;
    let Some(collection) = document.token_collection_of(token) else {
        return Ok(&base.value);
    };
    let mode = modes
        .get(&collection.id)
        .copied()
        .unwrap_or(collection.default_mode);
    Ok(collection
        .tokens
        .get(&token)
        .and_then(|member| member.mode_values.get(&mode))
        .unwrap_or(&base.value))
}

/// Accounts collection data against the document resource limits.
pub(super) fn account_token_collections(
    usage: &mut ResourceUsage,
    document: &Document,
    limits: ResourceLimits,
) -> Result<(), ResourceLimitExceeded> {
    check_limit(
        "token collections",
        document.token_collections.len(),
        PROFILE0_MAX_TOKEN_COLLECTIONS,
    )?;
    let mut members = 0_usize;
    for collection in document.token_collections.values() {
        check_limit(
            "token modes",
            collection.modes.len(),
            PROFILE0_MAX_TOKEN_MODES,
        )?;
        add_count(
            &mut members,
            collection.tokens.len(),
            "token collection members",
            limits.tokens,
        )?;
        add_string(usage, &collection.name, limits)?;
        for mode in &collection.modes {
            add_string(usage, &mode.name, limits)?;
        }
        for member in collection.tokens.values() {
            check_limit(
                "token mode values",
                member.mode_values.len(),
                PROFILE0_MAX_TOKEN_MODES,
            )?;
            for value in member.mode_values.values() {
                inspect_property_value(usage, value, limits)?;
            }
        }
    }
    let selections = document
        .token_mode_selections
        .values()
        .try_fold(0_usize, |total, selections| {
            total.checked_add(selections.len())
        })
        .unwrap_or(usize::MAX);
    check_limit(
        "token mode selections",
        selections,
        PROFILE0_MAX_TOKEN_MODE_SELECTIONS,
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "collection invariants stay together so each refusal code is auditable"
)]
pub(super) fn validate_token_collections(document: &Document, diagnostics: &mut Vec<Diagnostic>) {
    let required = required_schema_version(document);
    if document.schema_version < required {
        diagnostics.push_capped(Diagnostic::error(
            "MODEL_DOCUMENT_VERSION_TOO_LOW",
            format!(
                "document schema version {} cannot carry its content; version {required} is required",
                document.schema_version
            ),
            None,
        ));
    } else if document.schema_version > required
        && document.schema_version <= MAX_DOCUMENT_SCHEMA_VERSION
    {
        diagnostics.push_capped(Diagnostic::error(
            "MODEL_DOCUMENT_VERSION_NOT_MINIMAL",
            format!(
                "document schema version {} exceeds the minimum version {required} required by its content",
                document.schema_version
            ),
            None,
        ));
    }

    let mut claimed: BTreeSet<EntityId> = document.entities.keys().copied().collect();
    claimed.extend(document.tokens.keys().copied());
    claimed.insert(document.id);
    let mut membership: BTreeMap<EntityId, EntityId> = BTreeMap::new();

    for (key, collection) in &document.token_collections {
        if *key != collection.id {
            diagnostics.push_capped(collection_error(
                "MODEL_TOKEN_COLLECTION_KEY_MISMATCH",
                format!(
                    "token collection map key {key} differs from embedded id {}",
                    collection.id
                ),
            ));
        }
        if !claimed.insert(collection.id) {
            diagnostics.push_capped(collection_error(
                "MODEL_TOKEN_COLLECTION_ID_CONFLICT",
                format!(
                    "token collection id {} is already used by another record",
                    collection.id
                ),
            ));
        }
        if collection.name.is_empty() {
            diagnostics.push_capped(collection_error(
                "MODEL_TOKEN_COLLECTION_NAME_EMPTY",
                format!("token collection {} has an empty name", collection.id),
            ));
        }
        if collection.modes.is_empty() {
            diagnostics.push_capped(collection_error(
                "MODEL_TOKEN_COLLECTION_MODES_EMPTY",
                format!("token collection {} has no modes", collection.id),
            ));
        }
        let mut mode_names = BTreeSet::new();
        for mode in &collection.modes {
            if !claimed.insert(mode.id) {
                diagnostics.push_capped(collection_error(
                    "MODEL_TOKEN_MODE_ID_CONFLICT",
                    format!(
                        "token mode id {} is already used by another record",
                        mode.id
                    ),
                ));
            }
            if mode.name.is_empty() || !mode_names.insert(mode.name.as_str()) {
                diagnostics.push_capped(collection_error(
                    "MODEL_TOKEN_MODE_NAME_INVALID",
                    format!(
                        "token collection {} has an empty or duplicate mode name",
                        collection.id
                    ),
                ));
            }
        }
        if !collection.has_mode(collection.default_mode) {
            diagnostics.push_capped(collection_error(
                "MODEL_TOKEN_DEFAULT_MODE_MISSING",
                format!(
                    "token collection {} default mode {} is not one of its modes",
                    collection.id, collection.default_mode
                ),
            ));
        }
        for (token_id, member) in &collection.tokens {
            if let Some(previous) = membership.insert(*token_id, collection.id) {
                diagnostics.push_capped(collection_error(
                    "MODEL_TOKEN_MULTIPLE_COLLECTIONS",
                    format!(
                        "token {token_id} belongs to collections {previous} and {}",
                        collection.id
                    ),
                ));
            }
            let Some(token) = document.tokens.get(token_id) else {
                diagnostics.push_capped(collection_error(
                    "MODEL_TOKEN_COLLECTION_MEMBER_MISSING",
                    format!(
                        "token collection {} lists missing token {token_id}",
                        collection.id
                    ),
                ));
                continue;
            };
            check_typed_value(
                document,
                *token_id,
                member.token_type,
                &token.value,
                diagnostics,
            );
            for (mode, value) in &member.mode_values {
                if *mode == collection.default_mode || !collection.has_mode(*mode) {
                    diagnostics.push_capped(collection_error(
                        "MODEL_TOKEN_MODE_VALUE_INVALID",
                        format!(
                            "token {token_id} has a value for mode {mode}, which is not a non-default mode of collection {}",
                            collection.id
                        ),
                    ));
                }
                check_typed_value(document, *token_id, member.token_type, value, diagnostics);
            }
        }
    }

    for (entity, selections) in &document.token_mode_selections {
        if !document.entities.contains_key(entity) {
            diagnostics.push_capped(Diagnostic::error(
                "MODEL_TOKEN_MODE_SELECTION_ENTITY_MISSING",
                format!("token mode selection names missing entity {entity}"),
                None,
            ));
        }
        if selections.is_empty() {
            diagnostics.push_capped(Diagnostic::error(
                "MODEL_TOKEN_MODE_SELECTION_EMPTY",
                format!("entity {entity} has an empty token mode selection map"),
                Some(*entity),
            ));
        }
        for (collection, mode) in selections {
            let valid = document
                .token_collections
                .get(collection)
                .is_some_and(|candidate| candidate.has_mode(*mode));
            if !valid {
                diagnostics.push_capped(Diagnostic::error(
                    "MODEL_TOKEN_MODE_SELECTION_INVALID",
                    format!("entity {entity} selects mode {mode} of collection {collection}, which does not exist"),
                    Some(*entity),
                ));
            }
        }
    }

    validate_alias_graph(document, diagnostics);
}

fn collection_error(code: &str, message: String) -> Diagnostic {
    let mut diagnostic = Diagnostic::error(code, message, None);
    diagnostic.pointer = Some("/token_collections".to_owned());
    diagnostic
}

fn check_typed_value(
    document: &Document,
    token: EntityId,
    token_type: TokenType,
    value: &PropertyValue,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let matches = match value {
        PropertyValue::Token(target) => alias_target_matches(document, *target, token_type),
        literal => literal_matches_type(token_type, literal),
    };
    if !matches {
        diagnostics.push_capped(collection_error(
            "MODEL_TOKEN_TYPE_MISMATCH",
            format!("token {token} has a value that is not a {token_type:?} value or alias"),
        ));
    }
}

fn alias_target_matches(document: &Document, target: EntityId, token_type: TokenType) -> bool {
    if let Some(member) = document
        .token_collection_of(target)
        .and_then(|collection| collection.tokens.get(&target))
    {
        return member.token_type == token_type;
    }
    // Missing targets are reported by the alias graph; untyped targets must
    // resolve to a literal of the expected type.
    match resolve_token_value(document, target, &BTreeMap::new()) {
        Ok(literal) => literal_matches_type(token_type, literal),
        Err(TokenResolveError::Missing(_)) => true,
        Err(TokenResolveError::AliasDepth(_)) => false,
    }
}

fn validate_alias_graph(document: &Document, diagnostics: &mut Vec<Diagnostic>) {
    let mut edges: BTreeMap<EntityId, BTreeSet<EntityId>> = BTreeMap::new();
    for token in document.tokens.values() {
        if let PropertyValue::Token(target) = token.value {
            edges.entry(token.id).or_default().insert(target);
        }
    }
    for collection in document.token_collections.values() {
        for (token, member) in &collection.tokens {
            for value in member.mode_values.values() {
                if let PropertyValue::Token(target) = value {
                    edges.entry(*token).or_default().insert(*target);
                }
            }
        }
    }
    for targets in edges.values() {
        for target in targets {
            if !document.tokens.contains_key(target) {
                diagnostics.push_capped(collection_error(
                    "MODEL_TOKEN_MISSING",
                    format!("token alias target {target} does not exist"),
                ));
            }
        }
    }
    // Longest alias path per token, with cycle detection over the union of all
    // mode values. A cycle in any combination of modes is refused.
    let mut depth: BTreeMap<EntityId, usize> = BTreeMap::new();
    let mut reported = false;
    for start in edges.keys() {
        if depth.contains_key(start) {
            continue;
        }
        let mut on_stack = BTreeSet::new();
        let mut stack: Vec<(EntityId, Vec<EntityId>)> = vec![(
            *start,
            edges.get(start).into_iter().flatten().copied().collect(),
        )];
        on_stack.insert(*start);
        while let Some((node, pending)) = stack.last_mut() {
            let node = *node;
            if let Some(next) = pending.pop() {
                if on_stack.contains(&next) {
                    if !reported {
                        diagnostics.push_capped(collection_error(
                            "MODEL_TOKEN_ALIAS_CYCLE",
                            format!("token alias cycle through token {next}"),
                        ));
                        reported = true;
                    }
                    continue;
                }
                if depth.contains_key(&next) || !edges.contains_key(&next) {
                    continue;
                }
                on_stack.insert(next);
                stack.push((
                    next,
                    edges.get(&next).into_iter().flatten().copied().collect(),
                ));
            } else {
                let longest = edges
                    .get(&node)
                    .into_iter()
                    .flatten()
                    .map(|target| depth.get(target).copied().unwrap_or(0) + 1)
                    .max()
                    .unwrap_or(0);
                depth.insert(node, longest);
                on_stack.remove(&node);
                stack.pop();
            }
        }
    }
    if let Some((token, hops)) = depth
        .iter()
        .find(|(_, hops)| **hops > PROFILE0_MAX_TOKEN_ALIAS_DEPTH)
    {
        diagnostics.push_capped(collection_error(
            "MODEL_TOKEN_ALIAS_DEPTH_EXCEEDED",
            format!(
                "token {token} has an alias chain of {hops} hops; the limit is {PROFILE0_MAX_TOKEN_ALIAS_DEPTH}"
            ),
        ));
    }
}
