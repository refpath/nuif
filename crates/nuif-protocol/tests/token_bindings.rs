//! RFC 0019 token bindings on entity properties at the public patch
//! boundary, with independently stated resolved values.

use nuif_codec::{CanonicalText, DeterministicCbor, Encoder as _};
use nuif_core::{
    BoundProperty, CollectionToken, Color, ColorSpace, ComponentDefinition, Document, Entity,
    EntityId, EntityKind, LayoutFamily, PropertyValue, SizeIntent, TextContent, TextStyle, Token,
    TokenCollection, TokenMode, TokenType, expand_instances, srgb_color_value, validate,
};
use nuif_protocol::{ApplyError, Operation, Patch, Transaction, apply_patch_with_inverse};
use std::collections::BTreeMap;

const ROOT: EntityId = EntityId::new(2);
const CARD: EntityId = EntityId::new(3);
const LABEL: EntityId = EntityId::new(4);
const BADGE: EntityId = EntityId::new(5);
const DARK_FRAME: EntityId = EntityId::new(6);
const PLACED: EntityId = EntityId::new(7);
const SURFACE: EntityId = EntityId::new(10);
const SPACE: EntityId = EntityId::new(11);
const INK: EntityId = EntityId::new(12);
const THEME: EntityId = EntityId::new(20);
const LIGHT: EntityId = EntityId::new(21);
const DARK: EntityId = EntityId::new(22);

fn srgb(red: f32, green: f32, blue: f32) -> Color {
    Color {
        space: ColorSpace::Srgb,
        red,
        green,
        blue,
        alpha: 1.0,
    }
}

/// A version-1 document: a card with a label, a badge component and a
/// frame that will select the dark mode.
fn base() -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(ROOT, EntityKind::Container);
    root.children = vec![CARD, BADGE, DARK_FRAME];
    let mut card = Entity::new(CARD, EntityKind::Container);
    card.authored.layout.family = LayoutFamily::Stack;
    card.authored.fill = Some(srgb(0.5, 0.5, 0.5));
    card.children = vec![LABEL];
    let mut label = Entity::new(LABEL, EntityKind::Text);
    label.authored.text = Some(TextContent {
        content: "Hello".to_owned(),
        font: "Pinned".to_owned(),
        font_sha256: Some("a".repeat(64)),
        font_asset: None,
        size: 12.0,
        line_height: Some(12.0),
        style: TextStyle::default(),
    });
    let mut badge = Entity::new(BADGE, EntityKind::Component);
    badge.authored.width = SizeIntent::Fixed(10.0);
    badge.authored.height = SizeIntent::Fixed(10.0);
    let mut dark_frame = Entity::new(DARK_FRAME, EntityKind::Container);
    dark_frame.children = vec![PLACED];
    let placed = Entity::new(PLACED, EntityKind::Instance { component: BADGE });
    for entity in [root, card, label, badge, dark_frame, placed] {
        document.entities.insert(entity.id, entity);
    }
    document.roots.push(ROOT);
    document
}

fn token(id: EntityId, name: &str, value: PropertyValue) -> Operation {
    Operation::SetToken {
        token: Token {
            id,
            name: name.to_owned(),
            value,
        },
    }
}

fn theme() -> TokenCollection {
    TokenCollection {
        id: THEME,
        name: "Theme".to_owned(),
        modes: vec![
            TokenMode {
                id: LIGHT,
                name: "Light".to_owned(),
            },
            TokenMode {
                id: DARK,
                name: "Dark".to_owned(),
            },
        ],
        default_mode: LIGHT,
        tokens: BTreeMap::from([
            (
                SURFACE,
                CollectionToken {
                    token_type: TokenType::Color,
                    mode_values: BTreeMap::from([(DARK, srgb_color_value(0.0, 0.0, 0.0, 1.0))]),
                },
            ),
            (
                SPACE,
                CollectionToken {
                    token_type: TokenType::Dimension,
                    mode_values: BTreeMap::new(),
                },
            ),
            (
                INK,
                CollectionToken {
                    token_type: TokenType::Color,
                    mode_values: BTreeMap::new(),
                },
            ),
        ]),
    }
}

fn bind(entity: EntityId, property: BoundProperty, token: EntityId) -> Operation {
    Operation::SetTokenBinding {
        entity,
        property,
        token: Some(token),
    }
}

fn operations() -> Vec<Operation> {
    vec![
        token(SURFACE, "surface", srgb_color_value(1.0, 1.0, 1.0, 1.0)),
        token(SPACE, "space", PropertyValue::Real(8.0)),
        token(INK, "ink", srgb_color_value(1.0, 0.0, 0.0, 1.0)),
        Operation::SetTokenCollection {
            collection: theme(),
        },
        bind(CARD, BoundProperty::Fill, SURFACE),
        bind(CARD, BoundProperty::Gap, SPACE),
        bind(LABEL, BoundProperty::TextColor, INK),
        bind(BADGE, BoundProperty::Fill, SURFACE),
        Operation::SetComponentDefinition {
            entity: BADGE,
            value: Some(ComponentDefinition::default()),
        },
        Operation::SetTokenModeSelection {
            entity: DARK_FRAME,
            collection: THEME,
            mode: Some(DARK),
        },
    ]
}

fn patch(operations: Vec<Operation>) -> Patch {
    Patch {
        base_revision: None,
        transactions: vec![Transaction { id: 1, operations }],
    }
}

fn bound() -> Document {
    let mut document = base();
    apply_patch_with_inverse(&mut document, &patch(operations())).unwrap();
    document
}

#[test]
fn bindings_set_literals_from_tokens_and_their_inverse_restores_bytes() {
    let mut document = base();
    document.normalize_schema_version();
    let text = CanonicalText.encode(&document).unwrap();
    let cbor = DeterministicCbor.encode(&document).unwrap();
    let inverse = apply_patch_with_inverse(&mut document, &patch(operations())).unwrap();
    assert_eq!(document.schema_version, 6);
    let card = &document.entities[&CARD];
    assert_eq!(card.authored.fill, Some(srgb(1.0, 1.0, 1.0)));
    assert_eq!(card.authored.layout.gap, 8.0);
    assert_eq!(
        document.entities[&LABEL]
            .authored
            .text
            .as_ref()
            .unwrap()
            .style
            .color,
        Some(srgb(1.0, 0.0, 0.0))
    );
    assert_eq!(validate(&document), Vec::new());
    apply_patch_with_inverse(&mut document, &inverse).unwrap();
    assert_eq!(CanonicalText.encode(&document).unwrap(), text);
    assert_eq!(DeterministicCbor.encode(&document).unwrap(), cbor);
}

#[test]
fn literals_follow_token_values_and_mode_selections() {
    let mut document = bound();
    let before = CanonicalText.encode(&document).unwrap();
    let inverse = apply_patch_with_inverse(
        &mut document,
        &patch(vec![
            token(SPACE, "space", PropertyValue::Real(12.0)),
            Operation::SetTokenModeSelection {
                entity: ROOT,
                collection: THEME,
                mode: Some(DARK),
            },
        ]),
    )
    .unwrap();
    assert_eq!(document.entities[&CARD].authored.layout.gap, 12.0);
    assert_eq!(
        document.entities[&CARD].authored.fill,
        Some(srgb(0.0, 0.0, 0.0))
    );
    apply_patch_with_inverse(&mut document, &inverse).unwrap();
    assert_eq!(CanonicalText.encode(&document).unwrap(), before);
}

#[test]
fn instances_resolve_bindings_in_their_own_modes() {
    let document = bound();
    // The definition resolves in the light default; the instance sits under
    // a frame that selects dark.
    assert_eq!(
        document.entities[&BADGE].authored.fill,
        Some(srgb(1.0, 1.0, 1.0))
    );
    let expanded = expand_instances(&document).unwrap().document;
    assert_eq!(
        expanded.entities[&PLACED].authored.fill,
        Some(srgb(0.0, 0.0, 0.0))
    );
}

#[test]
fn invalid_bindings_are_refused_atomically() {
    let refused = |extra: Operation| {
        let mut operations = operations();
        operations.push(extra);
        let mut document = base();
        match apply_patch_with_inverse(&mut document, &patch(operations)) {
            Err(ApplyError::InvalidResult { codes }) => codes,
            other => panic!("expected a refusal, got {other:?}"),
        }
    };
    assert_eq!(
        refused(bind(CARD, BoundProperty::Opacity, EntityId::new(99))),
        ["TOKEN_BINDING_MISSING"]
    );
    assert_eq!(
        refused(bind(CARD, BoundProperty::PaddingTop, SURFACE)),
        ["TOKEN_BINDING_TYPE_MISMATCH"]
    );
    assert_eq!(
        refused(bind(CARD, BoundProperty::FontSize, SPACE)),
        ["TOKEN_BINDING_TARGET_INVALID"]
    );
    // A document written without refreshing is stale.
    let mut stale = bound();
    stale.entities.get_mut(&CARD).unwrap().authored.layout.gap = 3.0;
    let codes: Vec<String> = validate(&stale)
        .into_iter()
        .map(|diagnostic| diagnostic.code)
        .collect();
    assert_eq!(codes, ["TOKEN_BINDING_STALE"]);
    stale.refresh_token_bindings();
    assert_eq!(validate(&stale), Vec::new());
}

#[test]
fn overrides_replace_token_bindings_in_expansion() {
    let mut document = bound();
    apply_patch_with_inverse(
        &mut document,
        &patch(vec![Operation::SetInstanceState {
            entity: PLACED,
            value: Some(nuif_core::InstanceState {
                parameters: BTreeMap::new(),
                overrides: vec![nuif_core::Override {
                    path: Vec::new(),
                    value: nuif_core::OverrideValue::Fill(Some(srgb(0.0, 0.0, 1.0))),
                }],
            }),
        }]),
    )
    .unwrap();
    let expanded = expand_instances(&document).unwrap().document;
    let placed = &expanded.entities[&PLACED];
    assert_eq!(placed.authored.fill, Some(srgb(0.0, 0.0, 1.0)));
    assert!(placed.authored.token_bindings.is_empty());
}

#[test]
fn binding_overrides_rebind_after_literal_overrides() {
    let mut document = bound();
    apply_patch_with_inverse(
        &mut document,
        &patch(vec![Operation::SetInstanceState {
            entity: PLACED,
            value: Some(nuif_core::InstanceState {
                parameters: BTreeMap::new(),
                // Listed first by name, applied after the literal fill.
                overrides: vec![
                    nuif_core::Override {
                        path: Vec::new(),
                        value: nuif_core::OverrideValue::Binding {
                            property: BoundProperty::Fill,
                            token: Some(INK),
                        },
                    },
                    nuif_core::Override {
                        path: Vec::new(),
                        value: nuif_core::OverrideValue::Fill(Some(srgb(0.0, 0.0, 1.0))),
                    },
                ],
            }),
        }]),
    )
    .unwrap();
    let expanded = expand_instances(&document).unwrap().document;
    let placed = &expanded.entities[&PLACED];
    assert_eq!(placed.authored.token_bindings[&BoundProperty::Fill], INK);
    // The ink token has one value in every mode.
    assert_eq!(placed.authored.fill, Some(srgb(1.0, 0.0, 0.0)));
}
