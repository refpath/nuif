//! CPU raster behavior of authored entities and descendants.

use nuif_core::{
    Color, ColorSpace, CornerRadii, Document, Edges, Entity, EntityId, EntityKind, Point,
    ShapeKind, SizeIntent, Stroke, StrokeAlign,
};
use nuif_layout::{EvaluationContext, evaluate};
use nuif_render::{DrawCommand, RasterImage, RenderTarget, build_scene, render_cpu};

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

fn raster(document: &Document) -> RasterImage {
    let context = EvaluationContext::viewport(100.0, 100.0);
    let layout = evaluate(document, &context);
    let scene = build_scene(document, &layout, &context).unwrap();
    assert_eq!(scene.fidelity, [] as [nuif_render::RenderFidelity; 0]);
    render_cpu(
        &scene,
        RenderTarget {
            width: 100,
            height: 100,
            scale_factor: 1.0,
        },
    )
    .unwrap()
}

fn pixel(image: &RasterImage, x: usize, y: usize) -> &[u8] {
    &image.rgba[(y * 100 + x) * 4..][..4]
}

#[test]
fn opacity_composites_parent_and_overlapping_child_once() {
    let mut document = document();
    document.entities.get_mut(&ROOT).unwrap().authored.fill = None;
    document
        .entities
        .get_mut(&CARD)
        .unwrap()
        .authored
        .visual
        .opacity = 0.5;
    document.normalize_schema_version();
    let image = raster(&document);
    assert_eq!(pixel(&image, 5, 5), [191, 191, 191, 255]);
    assert_eq!(pixel(&image, 20, 20), [191, 191, 191, 255]);
    assert_eq!(pixel(&image, 45, 45), [255, 255, 255, 255]);
}

#[test]
fn rotating_a_rounded_clip_rotates_children_and_preserves_the_outside_stroke() {
    let mut document = document();
    document.entities.get_mut(&ROOT).unwrap().authored.fill = None;
    let authored = &mut document.entities.get_mut(&CARD).unwrap().authored;
    authored.position = Point { x: 20.0, y: 20.0 };
    authored.height = SizeIntent::Fixed(20.0);
    authored.fill = None;
    authored.visual.corner_radius = CornerRadii::uniform(6.0);
    authored.visual.clip_content = true;
    authored.visual.rotation = 90.0;
    authored.visual.stroke = Some(Stroke {
        color: nuif_core::black(),
        width: 2.0,
        align: StrokeAlign::Outside,
        sides: None,
    });

    let child = document.entities.get_mut(&DOT).unwrap();
    child.kind = EntityKind::Shape(ShapeKind::Rectangle);
    child.authored.position = Point { x: -5.0, y: -5.0 };
    child.authored.width = SizeIntent::Fixed(30.0);
    child.authored.height = SizeIntent::Fixed(20.0);
    document.normalize_schema_version();
    let image = raster(&document);
    assert_eq!(pixel(&image, 45, 20), [128, 128, 128, 255]);
    assert_eq!(pixel(&image, 50, 25), [0, 0, 0, 255]);
    assert_eq!(pixel(&image, 52, 25), [255, 255, 255, 255]);
    assert_eq!(pixel(&image, 49, 8), [255, 255, 255, 255]);
    assert_eq!(pixel(&image, 41, 43), [255, 255, 255, 255]);
}

#[test]
fn per_side_stroke_paints_above_its_child_in_containment_order() {
    let mut document = document();
    document.entities.get_mut(&ROOT).unwrap().authored.fill = None;
    let authored = &mut document.entities.get_mut(&CARD).unwrap().authored;
    authored.visual.stroke = Some(Stroke {
        color: nuif_core::black(),
        width: 10.0,
        align: StrokeAlign::Inside,
        sides: Some(Edges {
            top: 2.0,
            left: 4.0,
            ..Edges::default()
        }),
    });
    let child = document.entities.get_mut(&DOT).unwrap();
    child.authored.width = SizeIntent::Fixed(40.0);
    child.authored.height = SizeIntent::Fixed(40.0);
    child.kind = EntityKind::Shape(ShapeKind::Rectangle);
    document.normalize_schema_version();
    let image = raster(&document);
    assert_eq!(pixel(&image, 3, 20), [0, 0, 0, 255]);
    assert_eq!(pixel(&image, 4, 20), [128, 128, 128, 255]);
    assert_eq!(pixel(&image, 20, 1), [0, 0, 0, 255]);
    assert_eq!(pixel(&image, 39, 39), [128, 128, 128, 255]);
}
