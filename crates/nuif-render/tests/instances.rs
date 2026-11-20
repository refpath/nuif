//! RFC 0018: instances of defined components paint their materialized
//! subtrees; instances of components without a definition stay unsupported.

use nuif_core::{
    Color, ColorSpace, ComponentDefinition, Document, Entity, EntityId, EntityKind, InstanceState,
    Override, OverrideValue, SizeIntent, materialized_id,
};
use nuif_layout::{EvaluationContext, evaluate};
use nuif_render::{DrawCommand, build_scene};

const COMPONENT: EntityId = EntityId::new(10);
const SWATCH: EntityId = EntityId::new(11);
const INSTANCE: EntityId = EntityId::new(20);

fn red() -> Color {
    Color {
        space: ColorSpace::Srgb,
        red: 1.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    }
}

fn document(defined: bool) -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(EntityId::new(2), EntityKind::Container);
    root.children = vec![COMPONENT, INSTANCE];
    let mut component = Entity::new(COMPONENT, EntityKind::Component);
    component.authored.width = SizeIntent::Fixed(20.0);
    component.authored.height = SizeIntent::Fixed(20.0);
    component.children = vec![SWATCH];
    if defined {
        component.authored.component = Some(ComponentDefinition::default());
    }
    let mut swatch = Entity::new(SWATCH, EntityKind::Shape(nuif_core::ShapeKind::Rectangle));
    swatch.authored.width = SizeIntent::Fixed(10.0);
    swatch.authored.height = SizeIntent::Fixed(10.0);
    swatch.authored.fill = Some(Color {
        blue: 1.0,
        red: 0.0,
        ..red()
    });
    let mut instance = Entity::new(
        INSTANCE,
        EntityKind::Instance {
            component: COMPONENT,
        },
    );
    instance.authored.position.x = 50.0;
    instance.authored.width = SizeIntent::Fixed(20.0);
    instance.authored.height = SizeIntent::Fixed(20.0);
    if defined {
        instance.authored.instance = Some(InstanceState {
            parameters: std::collections::BTreeMap::new(),
            overrides: vec![Override {
                path: vec![SWATCH],
                value: OverrideValue::Fill(Some(red())),
            }],
        });
    }
    document.roots.push(root.id);
    for entity in [root, component, swatch, instance] {
        document.entities.insert(entity.id, entity);
    }
    document.normalize_schema_version();
    document
}

#[test]
fn materialized_instances_paint_with_their_overrides() {
    let document = document(true);
    let context = EvaluationContext::viewport(100.0, 50.0);
    let layout = evaluate(&document, &context);
    let scene = build_scene(&document, &layout, &context).unwrap();
    let materialized = materialized_id(INSTANCE, &[SWATCH]);
    let fill = scene.commands.iter().find_map(|command| match command {
        DrawCommand::Rect { entity, fill, .. } if *entity == materialized => Some(*fill),
        _ => None,
    });
    assert_eq!(fill, Some(nuif_render::Color::from(red())));
    assert!(
        scene
            .fidelity
            .iter()
            .all(|entry| entry.pointer != format!("/entities/{INSTANCE}/kind"))
    );
}

#[test]
fn undefined_components_keep_instances_unsupported() {
    let document = document(false);
    let context = EvaluationContext::viewport(100.0, 50.0);
    let layout = evaluate(&document, &context);
    let scene = build_scene(&document, &layout, &context).unwrap();
    assert!(
        scene
            .fidelity
            .iter()
            .any(|entry| entry.pointer == format!("/entities/{INSTANCE}/kind"))
    );
}
