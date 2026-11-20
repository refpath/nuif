//! Shared import analysis: governing declarations, types, aliases and slots.

use crate::scan::{self, Block};
use crate::value::{CssValue, Unit, parse_css_value, parse_literal};
use crate::{
    AdapterError, CssSource, CssTokenProfile, MAX_SCOPES, MAX_SOURCE_BYTES, MAX_SOURCES,
    MAX_TOKENS, SOURCE_FORMAT, derived_id,
};
use nuif_adapter::{
    AdapterReport, CorrespondenceRecord, CorrespondenceTarget, FidelityEntry, SourceSpan,
};
use nuif_core::{
    CollectionToken, Document, EntityId, Fidelity, PropertyValue, Severity, Token, TokenCollection,
    TokenMode, TokenType, validate,
};
use std::collections::{BTreeMap, BTreeSet};

/// Cascade position: source index, then byte offset.
pub(crate) type Order = (usize, usize);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SlotKind {
    Literal(Unit),
    Alias { fallback: Option<String> },
    FallbackLiteral { unit: Unit, target: String },
}

/// A governing declaration of an imported token and the modes it governs.
#[derive(Clone, Debug)]
pub(crate) struct Slot {
    pub token: EntityId,
    pub collection: usize,
    pub token_type: TokenType,
    pub modes: Vec<usize>,
    pub source: usize,
    pub span: SourceSpan,
    pub kind: SlotKind,
    pub order: Order,
}

pub(crate) struct CollectionInfo {
    pub id: EntityId,
    pub name: String,
    pub mode_ids: Vec<EntityId>,
}

pub(crate) struct Analysis {
    pub document: Document,
    pub collections: Vec<CollectionInfo>,
    pub slots: Vec<Slot>,
    /// Source index, custom property name and reason.
    pub unsupported: Vec<(usize, String, String)>,
    pub blocks: Vec<(usize, Block)>,
    /// Collection of each declared scope.
    pub scope_collections: Vec<usize>,
    /// Mode of each declared scope within its collection; `None` for base scopes.
    pub scope_modes: Vec<Option<usize>>,
    /// Every custom property declared anywhere in the sources.
    pub declared: BTreeSet<String>,
}

struct Declaration {
    name: String,
    source: usize,
    scope: usize,
    span: SourceSpan,
}

#[derive(Clone, Debug)]
enum Resolved {
    Literal {
        value: PropertyValue,
        token_type: TokenType,
        kind: SlotKind,
        span: SourceSpan,
    },
    Alias {
        target: String,
        fallback: Option<String>,
    },
}

/// Normalized selector → scope index, each scope's collection, and each
/// scope's mode within that collection (`None` for base scopes).
pub(crate) struct ScopeMaps {
    pub selectors: BTreeMap<String, usize>,
    pub collections: Vec<usize>,
    pub modes: Vec<Option<usize>>,
}

pub(crate) fn validate_profile(profile: &CssTokenProfile) -> Result<ScopeMaps, AdapterError> {
    let invalid = |reason: String| Err(AdapterError::InvalidProfile(reason));
    if profile.collections.is_empty() || profile.collections.len() > MAX_SCOPES {
        return invalid(format!(
            "between 1 and {MAX_SCOPES} collections are required"
        ));
    }
    let mut collection_names = BTreeSet::new();
    for collection in &profile.collections {
        if collection.name.trim().is_empty() || !collection_names.insert(collection.name.as_str()) {
            return invalid("collection names must be non-empty and unique".to_owned());
        }
        if collection.modes.is_empty() || collection.modes.len() > MAX_SCOPES {
            return invalid(format!(
                "collection `{}` needs between 1 and {MAX_SCOPES} modes",
                collection.name
            ));
        }
        let mut names = BTreeSet::new();
        if collection
            .modes
            .iter()
            .any(|mode| mode.trim().is_empty() || !names.insert(mode.as_str()))
        {
            return invalid(format!(
                "mode names of `{}` must be non-empty and unique",
                collection.name
            ));
        }
    }
    if profile.scopes.is_empty() || profile.scopes.len() > MAX_SCOPES {
        return invalid(format!("between 1 and {MAX_SCOPES} scopes are required"));
    }
    if profile
        .root_font_size_px
        .is_some_and(|root| !root.is_finite() || root <= 0.0)
    {
        return invalid("root font size must be a positive finite number".to_owned());
    }
    let mut maps = ScopeMaps {
        selectors: BTreeMap::new(),
        collections: Vec::with_capacity(profile.scopes.len()),
        modes: Vec::with_capacity(profile.scopes.len()),
    };
    for (index, scope) in profile.scopes.iter().enumerate() {
        let selector = scan::normalize_selector(&scope.selector);
        if selector.is_empty() {
            return invalid("scope selectors must be non-empty".to_owned());
        }
        if maps.selectors.insert(selector, index).is_some() {
            return invalid(format!("selector `{}` is declared twice", scope.selector));
        }
        let collection = match &scope.collection {
            None => 0,
            Some(name) => match profile
                .collections
                .iter()
                .position(|candidate| candidate.name == *name)
            {
                Some(position) => position,
                None => return invalid(format!("scope collection `{name}` is not declared")),
            },
        };
        maps.collections.push(collection);
        maps.modes.push(match &scope.mode {
            None => None,
            Some(mode) => match profile.collections[collection]
                .modes
                .iter()
                .position(|candidate| candidate == mode)
            {
                Some(position) => Some(position),
                None => {
                    return invalid(format!(
                        "scope mode `{mode}` is not a mode of `{}`",
                        profile.collections[collection].name
                    ));
                }
            },
        });
    }
    Ok(maps)
}

fn validate_sources(sources: &[CssSource]) -> Result<(), AdapterError> {
    if sources.is_empty() || sources.len() > MAX_SOURCES {
        return Err(AdapterError::InvalidSources(format!(
            "between 1 and {MAX_SOURCES} sources are required"
        )));
    }
    let mut names = BTreeSet::new();
    for source in sources {
        if source.text.len() > MAX_SOURCE_BYTES {
            return Err(AdapterError::SourceTooLarge);
        }
        if source.name.trim().is_empty() || !names.insert(source.name.as_str()) {
            return Err(AdapterError::InvalidSources(
                "source names must be non-empty and unique".to_owned(),
            ));
        }
    }
    Ok(())
}

/// Last declaration of a category, refusing same-source duplicates.
fn winner(declarations: &[&Declaration]) -> Result<Option<usize>, &'static str> {
    let mut sources = BTreeSet::new();
    for declaration in declarations {
        if !sources.insert(declaration.source) {
            return Err("declared more than once for one scope kind in one source");
        }
    }
    Ok(declarations.len().checked_sub(1))
}

/// Governing declaration per mode of the token's collection.
fn governing<'a>(
    group: &[&'a Declaration],
    modes: &[Option<usize>],
    mode_names: &[String],
) -> Result<Vec<&'a Declaration>, String> {
    let base: Vec<&Declaration> = group
        .iter()
        .copied()
        .filter(|declaration| modes[declaration.scope].is_none())
        .collect();
    let base_winner = winner(&base)
        .map_err(str::to_owned)?
        .map(|index| base[index]);
    let mut chosen = Vec::with_capacity(mode_names.len());
    for (mode, mode_name) in mode_names.iter().enumerate() {
        let specific: Vec<&Declaration> = group
            .iter()
            .copied()
            .filter(|declaration| modes[declaration.scope] == Some(mode))
            .collect();
        let declaration = match winner(&specific).map_err(str::to_owned)? {
            Some(index) => {
                let declaration = specific[index];
                if base_winner.is_some_and(|base| {
                    (base.source, base.span.start) > (declaration.source, declaration.span.start)
                }) {
                    return Err(format!(
                        "the `{mode_name}` declaration precedes the base declaration in cascade order"
                    ));
                }
                declaration
            }
            None => base_winner.ok_or_else(|| format!("no value for mode `{mode_name}`"))?,
        };
        chosen.push(declaration);
    }
    Ok(chosen)
}

fn resolve_declaration(
    sources: &[CssSource],
    declaration: &Declaration,
    declared: &BTreeSet<String>,
    root: Option<f64>,
    as_string: bool,
) -> Result<Resolved, String> {
    let text = &sources[declaration.source].text[declaration.span.start..declaration.span.end];
    let parsed = parse_css_value(text, root);
    if as_string && !matches!(parsed, Some(CssValue::Alias { .. })) {
        if !crate::value::is_raw_value(text) {
            return Err(format!("value `{text}` cannot be kept as a string token"));
        }
        return Ok(Resolved::Literal {
            value: PropertyValue::String(text.to_owned()),
            token_type: TokenType::String,
            kind: SlotKind::Literal(Unit::None),
            span: declaration.span,
        });
    }
    match parsed {
        Some(CssValue::Literal {
            value,
            token_type,
            unit,
        }) => Ok(Resolved::Literal {
            value,
            token_type,
            kind: SlotKind::Literal(unit),
            span: declaration.span,
        }),
        Some(CssValue::Alias {
            name: target,
            fallback,
        }) => {
            if declared.contains(&target) {
                return Ok(Resolved::Alias {
                    target,
                    fallback: fallback.map(|(start, end)| text[start..end].to_owned()),
                });
            }
            let Some((start, end)) = fallback else {
                return Err(format!(
                    "alias target --{target} is declared nowhere and has no fallback"
                ));
            };
            let Some(CssValue::Literal {
                value,
                token_type,
                unit,
            }) = parse_literal(&text[start..end], root)
            else {
                return Err(format!(
                    "alias target --{target} is declared nowhere and its fallback is outside the profile"
                ));
            };
            Ok(Resolved::Literal {
                value,
                token_type,
                kind: SlotKind::FallbackLiteral { unit, target },
                span: SourceSpan {
                    start: declaration.span.start + start,
                    end: declaration.span.start + end,
                },
            })
        }
        None => Err(format!("value `{text}` is outside {}", crate::PROFILE_NAME)),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "the cascade, typing and identity stages stay together so each fidelity outcome is auditable"
)]
pub(crate) fn analyze(
    sources: &[CssSource],
    profile: &CssTokenProfile,
) -> Result<Analysis, AdapterError> {
    validate_sources(sources)?;
    let maps = validate_profile(profile)?;
    let root = profile.root_font_size_px;

    let mut declarations = Vec::new();
    let mut blocks = Vec::new();
    let mut unsupported: BTreeMap<String, (usize, String)> = BTreeMap::new();
    let mut declared = BTreeSet::new();
    for (index, source) in sources.iter().enumerate() {
        let scanned = scan::scan(&source.text, &maps.selectors)?;
        for (name, reason) in scanned.rejected {
            declared.insert(name.clone());
            unsupported.entry(name).or_insert((index, reason));
        }
        for declaration in scanned.declarations {
            declared.insert(declaration.name.clone());
            declarations.push(Declaration {
                name: declaration.name,
                source: index,
                scope: declaration.scope,
                span: declaration.value,
            });
        }
        blocks.extend(scanned.blocks.into_iter().map(|block| (index, block)));
    }

    let mut by_name: BTreeMap<&str, Vec<&Declaration>> = BTreeMap::new();
    for declaration in &declarations {
        by_name
            .entry(declaration.name.as_str())
            .or_default()
            .push(declaration);
    }
    if by_name.len() > MAX_TOKENS {
        return Err(AdapterError::TooManyTokens);
    }

    let mut collection_of: BTreeMap<String, usize> = BTreeMap::new();
    let mut resolved: BTreeMap<String, Vec<(Resolved, Order)>> = BTreeMap::new();
    for (name, group) in &by_name {
        if unsupported.contains_key(*name) {
            continue;
        }
        let first_source = group[0].source;
        let collections: BTreeSet<usize> = group
            .iter()
            .map(|declaration| maps.collections[declaration.scope])
            .collect();
        let outcome = (|| {
            let [collection] = collections.iter().copied().collect::<Vec<_>>()[..] else {
                return Err("declared in scopes of more than one collection".to_owned());
            };
            let chosen = governing(group, &maps.modes, &profile.collections[collection].modes)?;
            let values = chosen
                .into_iter()
                .map(|declaration| {
                    resolve_declaration(
                        sources,
                        declaration,
                        &declared,
                        root,
                        profile.is_string_token(name),
                    )
                    .map(|value| (value, (declaration.source, declaration.span.start)))
                })
                .collect::<Result<Vec<_>, String>>()?;
            Ok((collection, values))
        })();
        match outcome {
            Ok((collection, values)) => {
                collection_of.insert((*name).to_owned(), collection);
                resolved.insert((*name).to_owned(), values);
            }
            Err(reason) => {
                unsupported.insert((*name).to_owned(), (first_source, reason));
            }
        }
    }

    // Types and alias propagation to a fixpoint.
    let mut types: BTreeMap<String, TokenType> = BTreeMap::new();
    loop {
        let mut changed = false;
        loop {
            let mut inner_changed = false;
            for (name, values) in &resolved {
                if unsupported.contains_key(name) {
                    continue;
                }
                let mut token_type = types.get(name).copied();
                let mut problem = None;
                for (value, _) in values {
                    let candidate = match value {
                        Resolved::Literal { token_type, .. } => Some(*token_type),
                        Resolved::Alias { target, .. } => {
                            if unsupported.contains_key(target) || !resolved.contains_key(target) {
                                problem = Some(format!("alias target --{target} is unsupported"));
                                break;
                            }
                            let target_collection = collection_of[target];
                            if target_collection != collection_of[name]
                                && profile.collections[target_collection].modes.len() != 1
                            {
                                problem = Some(format!(
                                    "alias target --{target} is in another collection with more than one mode"
                                ));
                                break;
                            }
                            types.get(target).copied()
                        }
                    };
                    match (token_type, candidate) {
                        (None, Some(candidate)) => token_type = Some(candidate),
                        (Some(current), Some(candidate)) if current != candidate => {
                            problem = Some("mode values have different types".to_owned());
                            break;
                        }
                        _ => {}
                    }
                }
                let source = values.first().map_or(0, |(_, order)| order.0);
                if let Some(reason) = problem {
                    unsupported.insert(name.clone(), (source, reason));
                    inner_changed = true;
                } else if let Some(token_type) = token_type
                    && types.insert(name.clone(), token_type) != Some(token_type)
                {
                    inner_changed = true;
                }
            }
            if !inner_changed {
                break;
            }
        }
        for (name, values) in &resolved {
            if !unsupported.contains_key(name) && !types.contains_key(name) {
                let source = values.first().map_or(0, |(_, order)| order.0);
                unsupported.insert(
                    name.clone(),
                    (
                        source,
                        "alias chain does not resolve to a supported literal".to_owned(),
                    ),
                );
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let collections: Vec<CollectionInfo> = profile
        .collections
        .iter()
        .map(|collection| CollectionInfo {
            id: derived_id(&["collection", &collection.name]),
            name: collection.name.clone(),
            mode_ids: collection
                .modes
                .iter()
                .map(|mode| derived_id(&["mode", &collection.name, mode]))
                .collect(),
        })
        .collect();
    let token_id = |name: &str| {
        derived_id(&[
            "token",
            &collections[collection_of.get(name).copied().unwrap_or(0)].name,
            name,
        ])
    };
    let mut document = Document::empty(derived_id(&["document", &collections[0].name]));
    let mut members: Vec<BTreeMap<EntityId, CollectionToken>> =
        collections.iter().map(|_| BTreeMap::new()).collect();
    let mut slots = Vec::new();
    for (name, values) in &resolved {
        if unsupported.contains_key(name) {
            continue;
        }
        let collection = collection_of[name];
        let mode_ids = &collections[collection].mode_ids;
        let id = token_id(name);
        let token_type = types[name];
        let neutral: Vec<PropertyValue> = values
            .iter()
            .map(|(value, _)| match value {
                Resolved::Literal { value, .. } => value.clone(),
                Resolved::Alias { target, .. } => PropertyValue::Token(token_id(target)),
            })
            .collect();
        let mode_values: BTreeMap<EntityId, PropertyValue> = neutral
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, value)| **value != neutral[0])
            .map(|(mode, value)| (mode_ids[mode], value.clone()))
            .collect();
        document.tokens.insert(
            id,
            Token {
                id,
                name: name.clone(),
                value: neutral[0].clone(),
            },
        );
        members[collection].insert(
            id,
            CollectionToken {
                token_type,
                mode_values,
            },
        );
        let mut grouped: BTreeMap<Order, Vec<usize>> = BTreeMap::new();
        for (mode, (_, order)) in values.iter().enumerate() {
            grouped.entry(*order).or_default().push(mode);
        }
        for (order, modes) in grouped {
            let (value, _) = &values[modes[0]];
            let (kind, span) = match value {
                Resolved::Literal { kind, span, .. } => (kind.clone(), *span),
                Resolved::Alias { fallback, .. } => {
                    let declaration = by_name[name.as_str()]
                        .iter()
                        .find(|declaration| (declaration.source, declaration.span.start) == order)
                        .expect("the governing declaration belongs to the token's group");
                    (
                        SlotKind::Alias {
                            fallback: fallback.clone(),
                        },
                        declaration.span,
                    )
                }
            };
            slots.push(Slot {
                token: id,
                collection,
                token_type,
                modes,
                source: order.0,
                span,
                kind,
                order,
            });
        }
    }
    for (index, (info, tokens)) in collections.iter().zip(members).enumerate() {
        if tokens.is_empty() {
            continue;
        }
        document.token_collections.insert(
            info.id,
            TokenCollection {
                id: info.id,
                name: info.name.clone(),
                modes: profile.collections[index]
                    .modes
                    .iter()
                    .zip(&info.mode_ids)
                    .map(|(name, id)| TokenMode {
                        id: *id,
                        name: name.clone(),
                    })
                    .collect(),
                default_mode: info.mode_ids[0],
                tokens,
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
    Ok(Analysis {
        document,
        collections,
        slots,
        unsupported: unsupported
            .into_iter()
            .map(|(name, (source, reason))| (source, name, reason))
            .collect(),
        blocks,
        scope_collections: maps.collections,
        scope_modes: maps.modes,
        declared,
    })
}

impl Analysis {
    pub(crate) fn pointer(&self, token: EntityId, collection: usize, mode: usize) -> String {
        let info = &self.collections[collection];
        if mode == 0 {
            format!("/tokens/{token}/value")
        } else {
            format!(
                "/token_collections/{}/tokens/{token}/mode_values/{}",
                info.id, info.mode_ids[mode]
            )
        }
    }

    pub(crate) fn reports(
        &self,
        sources: &[CssSource],
    ) -> Result<Vec<AdapterReport>, AdapterError> {
        let hash = nuif_codec::canonical_hash(&self.document)
            .map_err(|error| AdapterError::Canonical(error.to_string()))?;
        let mut reports = Vec::with_capacity(sources.len());
        for (index, source) in sources.iter().enumerate() {
            let mut fidelity = Vec::new();
            let mut correspondences = Vec::new();
            for slot in self.slots.iter().filter(|slot| slot.source == index) {
                for mode in &slot.modes {
                    let pointer = self.pointer(slot.token, slot.collection, *mode);
                    let status = match &slot.kind {
                        SlotKind::FallbackLiteral { target, .. } => Fidelity::Approximated {
                            reason: format!(
                                "--{target} is declared nowhere in the sources; the var() fallback is used"
                            ),
                        },
                        _ => Fidelity::Lossless,
                    };
                    fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Token { id: slot.token },
                        pointer: pointer.clone(),
                        status,
                    });
                    correspondences.push(CorrespondenceRecord {
                        target: CorrespondenceTarget::Token { id: slot.token },
                        pointer,
                        span: slot.span,
                    });
                }
            }
            for (_, name, reason) in self
                .unsupported
                .iter()
                .filter(|(source, ..)| *source == index)
            {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Document {
                        id: self.document.id,
                    },
                    pointer: format!("/css/{}/custom_properties/--{name}", source.name),
                    status: Fidelity::Unsupported {
                        reason: reason.clone(),
                    },
                });
            }
            correspondences.sort_by(|left, right| {
                (left.span.start, &left.pointer).cmp(&(right.span.start, &right.pointer))
            });
            reports.push(AdapterReport {
                schema_version: 1,
                source_format: SOURCE_FORMAT.to_owned(),
                canonical_hash: Some(hash.clone()),
                fidelity,
                correspondences,
                unmapped_source_preserved: true,
            });
        }
        Ok(reports)
    }
}
