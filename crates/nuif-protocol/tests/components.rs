//! RFC 0018 component parameters, variants, bindings and instance state at
//! the public patch boundary, with independently stated expansion results.

use nuif_codec::{CanonicalText, DeterministicCbor, Encoder as _};
use nuif_core::{
    BindingField, Color, ColorSpace, ComponentDefinition, ComponentParameter, ComponentVariant,
    Document, Edges, Entity, EntityId, EntityKind, FlowDirection, InstanceState, LayoutFamily,
    LayoutStyle, Override, OverrideValue, ParameterKind, ParameterValue, ShapeKind, SizeIntent,
    TextContent, TextStyle, expand_instances, materialized_id, validate,
};
use nuif_protocol::{ApplyError, Operation, Patch, Transaction, apply_patch_with_inverse};
use std::collections::BTreeMap;

const ROOT: EntityId = EntityId::new(1);
const BUTTON: EntityId = EntityId::new(10);
const LABEL: EntityId = EntityId::new(11);
const ICON: EntityId = EntityId::new(12);
const PLACED: EntityId = EntityId::new(20);
const CARD: EntityId = EntityId::new(30);
const NESTED: EntityId = EntityId::new(31);
const PLACED_CARD: EntityId = EntityId::new(40);

fn color(red: f32, green: f32, blue: f32) -> Color {
    Color {
        space: ColorSpace::Srgb,
        red,
        green,
        blue,
        alpha: 1.0,
    }
}

fn text(content: &str, size: f64) -> TextContent {
    TextContent {
        content: content.to_owned(),
        font: "Pinned".to_owned(),
        font_sha256: Some("a".repeat(64)),
        font_asset: None,
        size,
        line_height: Some(size),
        style: TextStyle::default(),
    }
}

fn stack(padding: f64) -> LayoutStyle {
    LayoutStyle {
        family: LayoutFamily::Stack,
        direction: FlowDirection::Row,
        gap: 4.0,
        padding: Edges {
            top: padding,
            right: padding,
            bottom: padding,
            left: padding,
        },
        ..LayoutStyle::default()
    }
}

/// A version-1 document with the entities but none of the RFC 0018 fields.
fn base() -> Document {
    let mut document = Document::empty(EntityId::new(2));
    let mut root = Entity::new(ROOT, EntityKind::Container);
    root.authored.width = SizeIntent::Fixed(400.0);
    root.authored.height = SizeIntent::Fixed(300.0);
    root.children = vec![BUTTON, PLACED, CARD, PLACED_CARD];
    let mut button = Entity::new(BUTTON, EntityKind::Component);
    button.authored.layout = stack(8.0);
    button.authored.fill = Some(color(0.0, 0.0, 1.0));
    button.children = vec![LABEL, ICON];
    let mut label = Entity::new(LABEL, EntityKind::Text);
    label.authored.text = Some(text("Click", 12.0));
    let mut icon = Entity::new(ICON, EntityKind::Shape(ShapeKind::Ellipse));
    icon.authored.width = SizeIntent::Fixed(12.0);
    icon.authored.height = SizeIntent::Fixed(12.0);
    let mut placed = Entity::new(PLACED, EntityKind::Instance { component: BUTTON });
    placed.authored.position.x = 200.0;
    let mut card = Entity::new(CARD, EntityKind::Component);
    card.authored.layout = stack(16.0);
    card.children = vec![NESTED];
    let nested = Entity::new(NESTED, EntityKind::Instance { component: BUTTON });
    let mut placed_card = Entity::new(PLACED_CARD, EntityKind::Instance { component: CARD });
    placed_card.authored.position.y = 150.0;
    for entity in [root, button, label, icon, placed, card, nested, placed_card] {
        document.entities.insert(entity.id, entity);
    }
    document.roots.push(ROOT);
    document
}

fn button_definition() -> ComponentDefinition {
    ComponentDefinition {
        parameters: vec![
            ComponentParameter {
                name: "Size".to_owned(),
                kind: ParameterKind::Enum {
                    options: vec!["Small".to_owned(), "Large".to_owned()],
                    default: "Small".to_owned(),
                },
            },
            ComponentParameter {
                name: "Show icon".to_owned(),
                kind: ParameterKind::Boolean { default: true },
            },
            ComponentParameter {
                name: "Text".to_owned(),
                kind: ParameterKind::Text {
                    default: "Click".to_owned(),
                },
            },
        ],
        variants: vec![ComponentVariant {
            alternate_tree: None,
            values: BTreeMap::from([("Size".to_owned(), "Large".to_owned())]),
            overrides: vec![
                Override {
                    path: Vec::new(),
                    value: OverrideValue::Layout(stack(12.0)),
                },
                Override {
                    path: vec![LABEL],
                    value: OverrideValue::Text(text("Click", 16.0)),
                },
            ],
        }],
    }
}

fn placed_state() -> InstanceState {
    InstanceState {
        parameters: BTreeMap::from([
            ("Size".to_owned(), ParameterValue::Enum("Large".to_owned())),
            ("Show icon".to_owned(), ParameterValue::Boolean(false)),
            ("Text".to_owned(), ParameterValue::Text("Go".to_owned())),
        ]),
        overrides: vec![
            Override {
                path: Vec::new(),
                value: OverrideValue::Fill(Some(color(0.0, 0.0, 0.0))),
            },
            Override {
                path: vec![LABEL],
                value: OverrideValue::Opacity(0.5),
            },
        ],
    }
}

fn operations() -> Vec<Operation> {
    vec![
        Operation::SetComponentDefinition {
            entity: BUTTON,
            value: Some(button_definition()),
        },
        Operation::SetBindings {
            entity: LABEL,
            value: BTreeMap::from([(BindingField::TextContent, "Text".to_owned())]),
        },
        Operation::SetBindings {
            entity: ICON,
            value: BTreeMap::from([(BindingField::Visible, "Show icon".to_owned())]),
        },
        Operation::SetInstanceState {
            entity: PLACED,
            value: Some(placed_state()),
        },
        Operation::SetComponentDefinition {
            entity: CARD,
            value: Some(ComponentDefinition::default()),
        },
        Operation::SetInstanceState {
            entity: NESTED,
            value: Some(InstanceState {
                parameters: BTreeMap::from([(
                    "Text".to_owned(),
                    ParameterValue::Text("Nested".to_owned()),
                )]),
                overrides: Vec::new(),
            }),
        },
        Operation::SetInstanceState {
            entity: PLACED_CARD,
            value: Some(InstanceState {
                parameters: BTreeMap::new(),
                overrides: vec![
                    Override {
                        path: vec![NESTED],
                        value: OverrideValue::Opacity(0.25),
                    },
                    Override {
                        path: vec![NESTED, ICON],
                        value: OverrideValue::Fill(Some(color(1.0, 0.0, 0.0))),
                    },
                ],
            }),
        },
    ]
}

fn patch(operations: Vec<Operation>) -> Patch {
    Patch {
        base_revision: None,
        transactions: vec![Transaction { id: 1, operations }],
    }
}

fn components() -> Document {
    let mut document = base();
    apply_patch_with_inverse(&mut document, &patch(operations())).unwrap();
    document
}

#[test]
fn component_fields_need_version_five_and_their_inverse_restores_bytes() {
    let mut document = base();
    document.normalize_schema_version();
    assert_eq!(document.schema_version, 1);
    let text = CanonicalText.encode(&document).unwrap();
    let cbor = DeterministicCbor.encode(&document).unwrap();
    let inverse = apply_patch_with_inverse(&mut document, &patch(operations())).unwrap();
    assert_eq!(document.schema_version, 5);
    let decoded = CanonicalText
        .decode_strict(&CanonicalText.encode(&document).unwrap())
        .unwrap();
    assert_eq!(decoded, document);
    apply_patch_with_inverse(&mut document, &inverse).unwrap();
    assert_eq!(document.schema_version, 1);
    assert_eq!(CanonicalText.encode(&document).unwrap(), text);
    assert_eq!(DeterministicCbor.encode(&document).unwrap(), cbor);
}

#[test]
fn expansion_applies_variant_bindings_and_overrides_in_order() {
    let document = components();
    let expansion = expand_instances(&document).unwrap();
    let expanded = &expansion.document;
    let root = &expanded.entities[&PLACED];
    let label_id = materialized_id(PLACED, &[LABEL]);
    let icon_id = materialized_id(PLACED, &[ICON]);
    assert_eq!(root.children, vec![label_id, icon_id]);
    // Root: component fill replaced by the instance override, the Large
    // variant's padding, the instance's own position.
    assert_eq!(root.authored.fill, Some(color(0.0, 0.0, 0.0)));
    assert_eq!(root.authored.layout.padding.left, 12.0);
    assert_eq!(root.authored.position.x, 200.0);
    let label = &expanded.entities[&label_id];
    let label_text = label.authored.text.as_ref().unwrap();
    // Variant text (size 16), then the bound text parameter, then opacity.
    assert_eq!(label_text.size, 16.0);
    assert_eq!(label_text.content, "Go");
    assert_eq!(label.authored.visual.opacity, 0.5);
    assert!(label.authored.bindings.is_empty());
    assert!(!expanded.entities[&icon_id].authored.visual.visible);
    assert_eq!(expansion.origins[&label_id], (PLACED, vec![LABEL]));
    // The definition itself is unchanged.
    assert_eq!(expanded.entities[&BUTTON], document.entities[&BUTTON]);
}

#[test]
fn nested_instances_receive_forwarded_overrides() {
    let document = components();
    let expanded = expand_instances(&document).unwrap().document;
    let nested = materialized_id(PLACED_CARD, &[NESTED]);
    let root = &expanded.entities[&PLACED_CARD];
    assert_eq!(root.children, vec![nested]);
    assert_eq!(root.authored.position.y, 150.0);
    let nested_root = &expanded.entities[&nested];
    assert_eq!(nested_root.kind, EntityKind::Instance { component: BUTTON });
    assert_eq!(nested_root.authored.visual.opacity, 0.25);
    let label = materialized_id(PLACED_CARD, &[NESTED, LABEL]);
    let icon = materialized_id(PLACED_CARD, &[NESTED, ICON]);
    assert_eq!(nested_root.children, vec![label, icon]);
    assert_eq!(
        expanded.entities[&label]
            .authored
            .text
            .as_ref()
            .unwrap()
            .content,
        "Nested"
    );
    assert_eq!(
        expanded.entities[&icon].authored.fill,
        Some(color(1.0, 0.0, 0.0))
    );
    // The nested instance inside the definition also expands in place.
    let in_place = materialized_id(NESTED, &[LABEL]);
    assert_eq!(
        expanded.entities[&NESTED].children,
        vec![in_place, materialized_id(NESTED, &[ICON])]
    );
}

#[test]
fn layout_evaluates_materialized_subtrees() {
    let document = components();
    let layout = nuif_layout::evaluate(
        &document,
        &nuif_layout::EvaluationContext::viewport(400.0, 300.0),
    );
    assert!(
        layout
            .diagnostics
            .iter()
            .all(|diagnostic| diagnostic.severity != nuif_core::Severity::Error),
        "{:?}",
        layout.diagnostics
    );
    let label = materialized_id(PLACED, &[LABEL]);
    let label_box = layout.boxes[&label];
    let root_box = layout.boxes[&PLACED];
    assert_eq!(label_box.x, root_box.x + 12.0);
    assert!(!layout.boxes.contains_key(&materialized_id(PLACED, &[ICON])));
}

fn refused(change: impl FnOnce(&mut Vec<Operation>)) -> Vec<String> {
    let mut operations = operations();
    change(&mut operations);
    let mut document = base();
    match apply_patch_with_inverse(&mut document, &patch(operations)) {
        Err(ApplyError::InvalidResult { codes }) => codes,
        other => panic!("expected an invalid result, got {other:?}"),
    }
}

fn set_state(operations: &mut [Operation], entity: EntityId, state: &InstanceState) {
    for operation in operations {
        if let Operation::SetInstanceState {
            entity: target,
            value,
        } = operation
            && *target == entity
        {
            *value = Some(state.clone());
        }
    }
}

#[test]
fn invalid_component_state_is_refused_atomically() {
    let mut state = placed_state();
    state
        .parameters
        .insert("Colour".to_owned(), ParameterValue::Boolean(true));
    assert_eq!(
        refused(|operations| set_state(operations, PLACED, &state)),
        ["INSTANCE_PARAMETER_INVALID"]
    );

    let mut state = placed_state();
    state
        .parameters
        .insert("Show icon".to_owned(), ParameterValue::Boolean(true));
    assert_eq!(
        refused(|operations| set_state(operations, PLACED, &state)),
        ["INSTANCE_PARAMETER_INVALID"]
    );

    let mut state = placed_state();
    state.overrides.push(Override {
        path: vec![NESTED],
        value: OverrideValue::Visible(false),
    });
    assert_eq!(
        refused(|operations| set_state(operations, PLACED, &state)),
        ["INSTANCE_OVERRIDE_INVALID"]
    );

    let mut state = placed_state();
    state.overrides.push(Override {
        path: vec![ICON],
        value: OverrideValue::Text(text("x", 10.0)),
    });
    assert_eq!(
        refused(|operations| set_state(operations, PLACED, &state)),
        ["INSTANCE_OVERRIDE_INVALID"]
    );

    let mut state = placed_state();
    state.overrides.push(Override {
        path: vec![LABEL],
        value: OverrideValue::Opacity(0.75),
    });
    assert_eq!(
        refused(|operations| set_state(operations, PLACED, &state)),
        ["INSTANCE_OVERRIDE_INVALID"]
    );

    let mut state = placed_state();
    state.overrides[1].value = OverrideValue::Opacity(2.0);
    let codes = refused(|operations| set_state(operations, PLACED, &state));
    assert!(
        codes.iter().all(|code| code.starts_with("VISUAL_")),
        "{codes:?}"
    );

    assert_eq!(
        refused(|operations| {
            operations.push(Operation::SetBindings {
                entity: ICON,
                value: BTreeMap::from([(BindingField::Visible, "Text".to_owned())]),
            });
        }),
        ["COMPONENT_BINDING_INVALID"]
    );
    assert_eq!(
        refused(|operations| {
            operations.push(Operation::SetFill {
                entity: PLACED,
                value: Some(color(1.0, 1.0, 1.0)),
            });
        }),
        ["INSTANCE_APPEARANCE_AUTHORED"]
    );
    assert_eq!(
        refused(|operations| {
            operations.push(Operation::SetInstanceState {
                entity: LABEL,
                value: Some(InstanceState::default()),
            });
        }),
        ["INSTANCE_STATE_MISPLACED"]
    );
}

#[test]
fn invalid_definitions_and_cycles_are_refused() {
    let mut definition = button_definition();
    definition.variants[0].values = BTreeMap::from([("Size".to_owned(), "Small".to_owned())]);
    assert_eq!(
        refused(|operations| {
            operations[0] = Operation::SetComponentDefinition {
                entity: BUTTON,
                value: Some(definition),
            };
        }),
        ["COMPONENT_VARIANT_INVALID", "INSTANCE_VARIANT_MISSING"]
    );

    let mut definition = button_definition();
    definition.parameters.push(ComponentParameter {
        name: "State".to_owned(),
        kind: ParameterKind::Enum {
            options: vec!["Rest".to_owned(), "Hover".to_owned()],
            default: "Rest".to_owned(),
        },
    });
    definition.variants[0]
        .values
        .insert("State".to_owned(), "Rest".to_owned());
    let mut state = placed_state();
    state
        .parameters
        .insert("State".to_owned(), ParameterValue::Enum("Hover".to_owned()));
    assert_eq!(
        refused(|operations| {
            operations[0] = Operation::SetComponentDefinition {
                entity: BUTTON,
                value: Some(definition),
            };
            set_state(operations, PLACED, &state);
        }),
        ["INSTANCE_VARIANT_MISSING"]
    );

    let mut document = base();
    document
        .entities
        .get_mut(&BUTTON)
        .unwrap()
        .children
        .push(EntityId::new(99));
    document.entities.insert(
        EntityId::new(99),
        Entity::new(EntityId::new(99), EntityKind::Instance { component: CARD }),
    );
    let codes = match apply_patch_with_inverse(&mut document, &patch(operations())) {
        Err(ApplyError::InvalidResult { codes }) => codes,
        other => panic!("expected an invalid result, got {other:?}"),
    };
    assert!(codes.contains(&"COMPONENT_CYCLE".to_owned()), "{codes:?}");
}

#[test]
fn documents_without_definitions_are_unchanged_by_expansion() {
    let document = base();
    assert_eq!(validate(&document), Vec::new());
    assert_eq!(expand_instances(&document).unwrap().document, document);
}

#[test]
fn parameter_overrides_set_nested_instance_values() {
    let mut document = components();
    let mut state = InstanceState {
        parameters: BTreeMap::new(),
        overrides: vec![
            Override {
                path: vec![NESTED],
                value: OverrideValue::Opacity(0.25),
            },
            Override {
                path: vec![NESTED],
                value: OverrideValue::Parameter {
                    name: "Text".to_owned(),
                    value: ParameterValue::Text("Overridden".to_owned()),
                },
            },
        ],
    };
    nuif_core::sort_overrides(&mut state.overrides);
    apply_patch_with_inverse(
        &mut document,
        &patch(vec![Operation::SetInstanceState {
            entity: PLACED_CARD,
            value: Some(state),
        }]),
    )
    .unwrap();
    let expanded = expand_instances(&document).unwrap().document;
    let label = materialized_id(PLACED_CARD, &[NESTED, LABEL]);
    assert_eq!(
        expanded.entities[&label]
            .authored
            .text
            .as_ref()
            .unwrap()
            .content,
        "Overridden"
    );
    // An unknown parameter of the nested component is refused.
    let mut refused = components();
    let codes = match apply_patch_with_inverse(
        &mut refused,
        &patch(vec![Operation::SetInstanceState {
            entity: PLACED_CARD,
            value: Some(InstanceState {
                parameters: BTreeMap::new(),
                overrides: vec![Override {
                    path: vec![NESTED],
                    value: OverrideValue::Parameter {
                        name: "Colour".to_owned(),
                        value: ParameterValue::Boolean(true),
                    },
                }],
            }),
        }]),
    ) {
        Err(ApplyError::InvalidResult { codes }) => codes,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(codes, ["INSTANCE_OVERRIDE_INVALID"]);
}

#[test]
fn structural_variant_and_slot_materialize_only_the_selected_content() {
    use nuif_codec::Decoder as _;

    let mut document = base();
    let slot_id = EntityId::new(50);
    let branch_id = EntityId::new(51);
    let alternate_slot = EntityId::new(52);
    for id in [slot_id, branch_id, alternate_slot] {
        document
            .entities
            .insert(id, Entity::new(id, EntityKind::Container));
    }
    document
        .entities
        .get_mut(&BUTTON)
        .unwrap()
        .children
        .extend([slot_id, branch_id]);
    document
        .entities
        .get_mut(&branch_id)
        .unwrap()
        .children
        .push(alternate_slot);
    let mut definition = button_definition();
    definition.variants[0].alternate_tree = Some(branch_id);
    definition.variants[0].overrides.clear();
    definition.parameters.push(ComponentParameter {
        name: "Body".to_owned(),
        kind: ParameterKind::Slot {
            preferred: vec![CARD],
        },
    });
    // CARD must neither reference BUTTON nor contain constraints that would
    // make this slot content recursive.
    document.entities.get_mut(&NESTED).unwrap().kind = EntityKind::Container;
    let operations = vec![
        Operation::SetComponentDefinition {
            entity: BUTTON,
            value: Some(definition),
        },
        Operation::SetComponentDefinition {
            entity: CARD,
            value: Some(ComponentDefinition::default()),
        },
        Operation::SetBindings {
            entity: slot_id,
            value: BTreeMap::from([(BindingField::Slot, "Body".to_owned())]),
        },
        Operation::SetBindings {
            entity: alternate_slot,
            value: BTreeMap::from([(BindingField::Slot, "Body".to_owned())]),
        },
        Operation::SetInstanceState {
            entity: PLACED,
            value: Some(InstanceState {
                parameters: BTreeMap::from([
                    ("Size".to_owned(), ParameterValue::Enum("Large".to_owned())),
                    ("Body".to_owned(), ParameterValue::Slot(vec![CARD])),
                ]),
                overrides: Vec::new(),
            }),
        },
    ];
    let before = DeterministicCbor.encode(&document).unwrap();
    let inverse = apply_patch_with_inverse(&mut document, &patch(operations)).unwrap();
    assert_eq!(document.schema_version, 8);
    let bytes = DeterministicCbor.encode(&document).unwrap();
    assert_eq!(DeterministicCbor.decode(&bytes).unwrap(), document);
    let expansion = expand_instances(&document).unwrap();
    let entities = &expansion.document.entities;
    let copy = materialized_id(PLACED, &[alternate_slot]);
    let placed_card = materialized_id(PLACED, &[alternate_slot, CARD]);
    assert_eq!(entities[&BUTTON].children, [LABEL, ICON, slot_id]);
    assert_eq!(entities[&PLACED].children, [copy]);
    assert_eq!(entities[&copy].children, [placed_card]);
    assert_eq!(
        entities[&placed_card].kind,
        EntityKind::Instance { component: CARD }
    );
    assert!(!entities.contains_key(&materialized_id(PLACED, &[slot_id])));

    let duplicate = patch(vec![Operation::SetInstanceState {
        entity: PLACED,
        value: Some(InstanceState {
            parameters: BTreeMap::from([(
                "Body".to_owned(),
                ParameterValue::Slot(vec![CARD, CARD]),
            )]),
            overrides: Vec::new(),
        }),
    }]);
    assert!(matches!(
        apply_patch_with_inverse(&mut document, &duplicate),
        Err(ApplyError::InvalidResult { codes }) if codes == ["INSTANCE_PARAMETER_INVALID"]
    ));
    assert_eq!(DeterministicCbor.encode(&document).unwrap(), bytes);
    apply_patch_with_inverse(&mut document, &inverse).unwrap();
    assert_eq!(DeterministicCbor.encode(&document).unwrap(), before);
}
