//! Span-exact synchronization of edited token values back into CSS sources.

use crate::analyze::{Analysis, Order, SlotKind, analyze};
use crate::value::{Unit, literal_text};
use crate::{
    AdapterError, CssSource, CssTokenProfile, RetainedSources, SynchronizedSources, derived_id,
};
use nuif_adapter::{CorrespondenceTarget, SourceEdit, SourceSpan, apply_scalar_edits};
use nuif_core::{Document, EntityId, PropertyValue, TokenCollection, TokenType};
use std::collections::BTreeMap;

fn effective(document: &Document, token: EntityId, mode: EntityId) -> Option<&PropertyValue> {
    let collection = document.token_collection_of(token)?;
    let base = &document.tokens.get(&token)?.value;
    if mode == collection.default_mode {
        Some(base)
    } else {
        Some(
            collection
                .tokens
                .get(&token)?
                .mode_values
                .get(&mode)
                .unwrap_or(base),
        )
    }
}

fn collection_shell(collection: &TokenCollection) -> TokenCollection {
    TokenCollection {
        tokens: BTreeMap::new(),
        ..collection.clone()
    }
}

fn document_shell(document: &Document) -> Document {
    let mut shell = document.clone();
    shell.tokens.clear();
    for collection in shell.token_collections.values_mut() {
        *collection = collection_shell(collection);
    }
    shell
}

fn unsupported(reason: impl Into<String>) -> AdapterError {
    AdapterError::UnsupportedChange(reason.into())
}

fn token_type(document: &Document, token: EntityId) -> Option<TokenType> {
    document
        .token_collection_of(token)
        .and_then(|collection| collection.tokens.get(&token))
        .map(|member| member.token_type)
}

/// CSS text for `value` written into a slot of `kind`.
fn slot_text(
    edited: &Document,
    token_type: TokenType,
    kind: &SlotKind,
    value: &PropertyValue,
    root: Option<f64>,
    pointer: &str,
) -> Result<String, AdapterError> {
    let unrepresentable = || AdapterError::UnrepresentableValue {
        pointer: pointer.to_owned(),
    };
    let alias_name = |target: &EntityId| {
        edited
            .tokens
            .get(target)
            .map(|token| token.name.clone())
            .ok_or_else(unrepresentable)
    };
    match (kind, value) {
        (SlotKind::FallbackLiteral { unit, .. }, PropertyValue::Token(_)) => {
            let _ = unit;
            Err(unrepresentable())
        }
        (SlotKind::FallbackLiteral { unit, .. }, literal) => {
            literal_text(token_type, *unit, literal, root).ok_or_else(unrepresentable)
        }
        (
            SlotKind::Alias {
                fallback: Some(fallback),
            },
            PropertyValue::Token(target),
        ) => Ok(format!("var(--{}, {fallback})", alias_name(target)?)),
        (_, PropertyValue::Token(target)) => Ok(format!("var(--{})", alias_name(target)?)),
        (SlotKind::Literal(unit), literal) => {
            literal_text(token_type, *unit, literal, root).ok_or_else(unrepresentable)
        }
        (SlotKind::Alias { .. }, literal) => {
            literal_text(token_type, Unit::Px, literal, root).ok_or_else(unrepresentable)
        }
    }
}

/// Where a new declaration goes: the last block of `collection`'s scope with
/// `mode` (`None`: a base scope) after `after` in cascade order.
#[derive(Clone, Copy)]
struct Target {
    collection: usize,
    mode: Option<usize>,
    after: Option<Order>,
}

struct Insertions {
    /// (source, offset) → text in insertion order.
    pending: BTreeMap<(usize, usize), String>,
}

impl Insertions {
    fn insert(
        &mut self,
        analysis: &Analysis,
        sources: &[CssSource],
        target: Target,
        name: &str,
        text: &str,
    ) -> Result<Order, AdapterError> {
        let Target {
            collection,
            mode,
            after,
        } = target;
        let block = analysis
            .blocks
            .iter()
            .filter(|(_, block)| {
                analysis.scope_collections[block.scope] == collection
                    && analysis.scope_modes[block.scope] == mode
            })
            .filter(|(source, block)| after.is_none_or(|after| (*source, block.close) > after))
            .max_by_key(|(source, block)| (*source, block.close))
            .ok_or_else(|| {
                unsupported(format!(
                    "no declared scope block can receive --{name} for this mode"
                ))
            })?;
        let (source, block) = block;
        if !block.terminated {
            return Err(unsupported(format!(
                "the block receiving --{name} lacks a final semicolon"
            )));
        }
        let css = &sources[*source].text;
        let line_start = css[..block.close].rfind('\n').map_or(0, |index| index + 1);
        let (offset, declaration) = if line_start > 0
            && css[line_start..block.close]
                .bytes()
                .all(|byte| byte == b' ' || byte == b'\t')
        {
            let indent = block.indent.as_deref().unwrap_or("  ");
            (line_start, format!("{indent}--{name}: {text};\n"))
        } else {
            (block.close, format!("--{name}: {text}; "))
        };
        self.pending
            .entry((*source, offset))
            .or_default()
            .push_str(&declaration);
        Ok((*source, block.close))
    }
}

fn collection_index(
    analysis: &Analysis,
    edited: &Document,
    token: EntityId,
) -> Result<usize, AdapterError> {
    let collection = edited
        .token_collection_of(token)
        .ok_or_else(|| unsupported(format!("token {token} is outside the collections")))?;
    analysis
        .collections
        .iter()
        .position(|info| info.id == collection.id)
        .ok_or_else(|| {
            unsupported(format!(
                "collection {} is not in the profile",
                collection.name
            ))
        })
}

fn remap_document(edited: &Document, remapped: &BTreeMap<EntityId, EntityId>) -> Document {
    let mut document = edited.clone();
    let rewrite = |value: &mut PropertyValue| {
        if let PropertyValue::Token(target) = value
            && let Some(new) = remapped.get(target)
        {
            *target = *new;
        }
    };
    for (old, new) in remapped {
        if let Some(mut token) = document.tokens.remove(old) {
            token.id = *new;
            document.tokens.insert(*new, token);
        }
        for collection in document.token_collections.values_mut() {
            if let Some(member) = collection.tokens.remove(old) {
                collection.tokens.insert(*new, member);
            }
        }
    }
    for token in document.tokens.values_mut() {
        rewrite(&mut token.value);
    }
    for collection in document.token_collections.values_mut() {
        for member in collection.tokens.values_mut() {
            for value in member.mode_values.values_mut() {
                rewrite(value);
            }
        }
    }
    document
}

/// Writes edited token values back into the retained sources.
///
/// Value changes replace exactly the governing declaration's value span (a
/// `var()` fallback span for fallback-imported values). A mode whose value
/// diverges from a shared base declaration receives a new declaration in the
/// last block of that mode's scope after the base declaration. A new token is
/// inserted into the last base-scope block (or each mode's block when the
/// profile has no base scope); its id is remapped to the id the CSS assigns.
/// Every other byte is retained.
///
/// # Errors
///
/// Rejects stale sources, removals, renames, collection or mode changes,
/// non-token content, values without an exact CSS representation, insertions
/// without a receiving block and output that does not re-import to the edited
/// document.
#[expect(
    clippy::too_many_lines,
    reason = "edit planning stays together so each refusal is auditable"
)]
pub fn synchronize_sources(
    retained: &RetainedSources,
    edited: &Document,
    profile: &CssTokenProfile,
) -> Result<SynchronizedSources, AdapterError> {
    let analysis = analyze(&retained.sources, profile)?;
    if analysis.document != retained.document {
        return Err(AdapterError::StaleSource);
    }
    let before = &retained.document;
    if document_shell(edited) != document_shell(before) {
        return Err(unsupported(
            "only token values and new tokens in the existing collection are in this profile",
        ));
    }
    let root = profile.root_font_size_px;
    for (id, token) in &before.tokens {
        match edited.tokens.get(id) {
            None => return Err(unsupported(format!("removing --{}", token.name))),
            Some(edited_token) if edited_token.name != token.name => {
                return Err(unsupported(format!("renaming --{}", token.name)));
            }
            Some(_) => {}
        }
        if token_type(edited, *id) != token_type(before, *id) {
            return Err(unsupported(format!(
                "changing the type of --{}",
                token.name
            )));
        }
    }
    let mut remapped = BTreeMap::new();
    let mut new_tokens = BTreeMap::new();
    for (id, token) in &edited.tokens {
        if before.tokens.contains_key(id) {
            continue;
        }
        if token_type(edited, *id).is_none() {
            return Err(unsupported(format!(
                "--{} is outside the collection",
                token.name
            )));
        }
        if analysis.declared.contains(&token.name)
            || !token
                .name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
            || token.name.is_empty()
        {
            return Err(unsupported(format!(
                "new token --{} is already declared or is not an ASCII identifier",
                token.name
            )));
        }
        let collection = collection_index(&analysis, edited, *id)?;
        let css_id = derived_id(&["token", &analysis.collections[collection].name, &token.name]);
        if css_id != *id {
            remapped.insert(*id, css_id);
        }
        new_tokens.insert(token.name.clone(), *id);
    }

    let mut edits: Vec<Vec<SourceEdit>> = vec![Vec::new(); retained.sources.len()];
    let mut insertions = Insertions {
        pending: BTreeMap::new(),
    };
    for slot in &analysis.slots {
        let name = &before.tokens[&slot.token].name;
        let mode_ids = &analysis.collections[slot.collection].mode_ids;
        let new_values: Vec<&PropertyValue> = slot
            .modes
            .iter()
            .map(|mode| effective(edited, slot.token, mode_ids[*mode]))
            .collect::<Option<_>>()
            .ok_or(AdapterError::SynchronizationMismatch)?;
        let old_value = effective(before, slot.token, mode_ids[slot.modes[0]])
            .ok_or(AdapterError::SynchronizationMismatch)?;
        if new_values.iter().all(|value| *value == old_value) {
            continue;
        }
        let chosen = new_values[0];
        let pointer = analysis.pointer(slot.token, slot.collection, slot.modes[0]);
        if chosen != old_value {
            edits[slot.source].push(SourceEdit {
                target: CorrespondenceTarget::Token { id: slot.token },
                pointer: pointer.clone(),
                span: slot.span,
                replacement: slot_text(
                    edited,
                    slot.token_type,
                    &slot.kind,
                    chosen,
                    root,
                    &pointer,
                )?,
            });
        }
        for (mode, value) in slot.modes.iter().zip(&new_values).skip(1) {
            if *value != chosen {
                let text = slot_text(
                    edited,
                    slot.token_type,
                    &SlotKind::Literal(Unit::Px),
                    value,
                    root,
                    &analysis.pointer(slot.token, slot.collection, *mode),
                )?;
                insertions.insert(
                    &analysis,
                    &retained.sources,
                    Target {
                        collection: slot.collection,
                        mode: Some(*mode),
                        after: Some(slot.order),
                    },
                    name,
                    &text,
                )?;
            }
        }
    }

    for (name, id) in &new_tokens {
        let kind = SlotKind::Literal(Unit::Px);
        let token_type = token_type(edited, *id).ok_or(AdapterError::SynchronizationMismatch)?;
        let collection = collection_index(&analysis, edited, *id)?;
        let has_base = analysis.blocks.iter().any(|(_, block)| {
            analysis.scope_collections[block.scope] == collection
                && analysis.scope_modes[block.scope].is_none()
        });
        let values: Vec<&PropertyValue> = analysis.collections[collection]
            .mode_ids
            .iter()
            .map(|mode| effective(edited, *id, *mode))
            .collect::<Option<_>>()
            .ok_or(AdapterError::SynchronizationMismatch)?;
        let pointer = format!("/tokens/{id}");
        let sources = &retained.sources;
        if has_base {
            let text = slot_text(edited, token_type, &kind, values[0], root, &pointer)?;
            let base = insertions.insert(
                &analysis,
                sources,
                Target {
                    collection,
                    mode: None,
                    after: None,
                },
                name,
                &text,
            )?;
            for (mode, value) in values.iter().enumerate().skip(1) {
                if *value != values[0] {
                    let text = slot_text(edited, token_type, &kind, value, root, &pointer)?;
                    insertions.insert(
                        &analysis,
                        sources,
                        Target {
                            collection,
                            mode: Some(mode),
                            after: Some(base),
                        },
                        name,
                        &text,
                    )?;
                }
            }
        } else {
            for (mode, value) in values.iter().enumerate() {
                let text = slot_text(edited, token_type, &kind, value, root, &pointer)?;
                insertions.insert(
                    &analysis,
                    sources,
                    Target {
                        collection,
                        mode: Some(mode),
                        after: None,
                    },
                    name,
                    &text,
                )?;
            }
        }
    }
    for ((source, offset), text) in insertions.pending {
        edits[source].push(SourceEdit {
            target: CorrespondenceTarget::Document { id: before.id },
            pointer: format!("/css/{}/insert/{offset}", retained.sources[source].name),
            span: SourceSpan {
                start: offset,
                end: offset,
            },
            replacement: text,
        });
    }

    let mut sources = Vec::with_capacity(retained.sources.len());
    for (source, source_edits) in retained.sources.iter().zip(edits.iter_mut()) {
        source_edits.sort_by_key(|edit| (edit.span.start, edit.span.end));
        let text = apply_scalar_edits(&source.text, source_edits)
            .map_err(|_| AdapterError::SynchronizationMismatch)?;
        sources.push(CssSource {
            name: source.name.clone(),
            text,
        });
    }
    let result = analyze(&sources, profile)?;
    let mut expected = remap_document(edited, &remapped);
    expected.collapse_redundant_mode_values();
    if result.document != expected {
        return Err(AdapterError::SynchronizationMismatch);
    }
    let reports = result.reports(&sources)?;
    Ok(SynchronizedSources {
        sources,
        edits,
        reports,
        remapped,
    })
}
