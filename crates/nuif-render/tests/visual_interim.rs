//! RFC 0016 interim render contract: hidden subtrees emit nothing; other
//! visual properties are reported unsupported and their subtree emits
//! nothing, never a drawing that pretends the property is absent.

use nuif_core::{Color, ColorSpace, Document, Entity, EntityId, EntityKind, ShapeKind, SizeIntent};
use nuif_layout::{EvaluationContext, evaluate};
use nuif_render::{DrawCommand, build_scene};

const ROOT: EntityId = EntityId::new(2);
const CARD: EntityId = EntityId::new(3);
const DOT: EntityId = EntityId::new(4);

fn grey() -> Color {
    Color {
        space: ColorSpace::Srgb,
        red: 0.5,
        green: 0.5,
        blue: 0.5,
        alpha: 1.0,
    }
}

fn document() -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(ROOT, EntityKind::Container);
    root.children = vec![CARD];
    root.authored.fill = Some(grey());
    let mut card = Entity::new(CARD, EntityKind::Container);
    card.children = vec![DOT];
    card.authored.fill = Some(grey());
    card.authored.width = SizeIntent::Fixed(40.0);
    card.authored.height = SizeIntent::Fixed(40.0);
    let mut dot = Entity::new(DOT, EntityKind::Shape(ShapeKind::Ellipse));
    dot.authored.fill = Some(grey());
    dot.authored.width = SizeIntent::Fixed(10.0);
    dot.authored.height = SizeIntent::Fixed(10.0);
    document.roots.push(ROOT);
    for entity in [root, card, dot] {
        document.entities.insert(entity.id, entity);
    }
    document
}

fn drawn(document: &Document) -> (Vec<EntityId>, Vec<String>) {
    let context = EvaluationContext::viewport(100.0, 100.0);
    let layout = evaluate(document, &context);
    let scene = build_scene(document, &layout, &context).unwrap();
    let entities = scene
        .commands
        .iter()
        .map(|command| match command {
            DrawCommand::Rect { entity, .. } | DrawCommand::Ellipse { entity, .. } => *entity,
            other => panic!("unexpected command {other:?}"),
        })
        .collect();
    let pointers = scene
        .fidelity
        .iter()
        .map(|entry| entry.pointer.clone())
        .collect();
    (entities, pointers)
}

#[test]
fn hidden_subtrees_emit_nothing() {
    assert_eq!(drawn(&document()).0, [ROOT, CARD, DOT]);
    let mut document = document();
    document
        .entities
        .get_mut(&CARD)
        .unwrap()
        .authored
        .visual
        .visible = false;
    document.normalize_schema_version();
    let (entities, pointers) = drawn(&document);
    assert_eq!(entities, [ROOT]);
    assert_eq!(pointers, Vec::<String>::new());
}

#[test]
fn unrendered_visual_properties_are_reported_and_suppress_their_subtree() {
    let mut document = document();
    document
        .entities
        .get_mut(&CARD)
        .unwrap()
        .authored
        .visual
        .opacity = 0.5;
    document.normalize_schema_version();
    let (entities, pointers) = drawn(&document);
    assert_eq!(entities, [ROOT]);
    assert_eq!(
        pointers,
        [format!("/entities/{CARD}/authored/visual/opacity")]
    );
}
