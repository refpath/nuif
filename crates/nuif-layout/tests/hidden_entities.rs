//! RFC 0016: hidden entities get no box and no flow or grid slot; other
//! visual properties leave boxes unchanged.

use nuif_core::{
    CornerRadii, Document, Entity, EntityId, EntityKind, FlowDirection, GridTrack, LayoutFamily,
    ShapeKind, SizeIntent,
};
use nuif_layout::{EvaluationContext, evaluate};

fn shape(id: u128, size: f64) -> Entity {
    let mut entity = Entity::new(EntityId::new(id), EntityKind::Shape(ShapeKind::Rectangle));
    entity.authored.width = SizeIntent::Fixed(size);
    entity.authored.height = SizeIntent::Fixed(size);
    entity
}

fn stack() -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(EntityId::new(2), EntityKind::Container);
    root.authored.layout.family = LayoutFamily::Stack;
    root.authored.layout.direction = FlowDirection::Column;
    root.authored.layout.gap = 10.0;
    root.children = vec![EntityId::new(3), EntityId::new(4), EntityId::new(5)];
    document.roots.push(root.id);
    document.entities.insert(root.id, root);
    for id in 3..=5 {
        document.entities.insert(EntityId::new(id), shape(id, 20.0));
    }
    document
}

fn hide(document: &mut Document, id: u128) {
    document
        .entities
        .get_mut(&EntityId::new(id))
        .unwrap()
        .authored
        .visual
        .visible = false;
    document.normalize_schema_version();
}

#[test]
fn hidden_children_leave_stack_flow_and_gaps() {
    let context = EvaluationContext::viewport(100.0, 200.0);
    let visible = evaluate(&stack(), &context);
    assert_eq!(visible.boxes[&EntityId::new(5)].y, 60.0);

    let mut document = stack();
    hide(&mut document, 4);
    let layout = evaluate(&document, &context);
    assert_eq!(layout.diagnostics, Vec::new());
    assert!(!layout.boxes.contains_key(&EntityId::new(4)));
    // 20 (first) + one gap of 10: the hidden child takes no slot and no gap.
    assert_eq!(layout.boxes[&EntityId::new(5)].y, 30.0);
}

#[test]
fn hidden_roots_and_grid_children_get_no_box_or_cell() {
    let context = EvaluationContext::viewport(100.0, 100.0);
    let mut document = stack();
    hide(&mut document, 2);
    let layout = evaluate(&document, &context);
    assert!(layout.boxes.is_empty());

    let mut grid = stack();
    let root = grid.entities.get_mut(&EntityId::new(2)).unwrap();
    root.authored.layout.family = LayoutFamily::Grid;
    root.authored.layout.gap = 0.0;
    root.authored.layout.grid.columns = vec![GridTrack::Fixed(30.0), GridTrack::Fixed(30.0)];
    root.authored.layout.grid.rows = vec![GridTrack::Fixed(30.0)];
    // Three children in a two-cell grid are invalid; hiding one makes it fit.
    hide(&mut grid, 3);
    let layout = evaluate(&grid, &context);
    assert_eq!(layout.diagnostics, Vec::new());
    assert_eq!(layout.boxes[&EntityId::new(4)].x, 0.0);
    assert_eq!(layout.boxes[&EntityId::new(5)].x, 30.0);
}

#[test]
fn other_visual_properties_do_not_move_boxes() {
    let context = EvaluationContext::viewport(100.0, 200.0);
    let before = evaluate(&stack(), &context);
    let mut document = stack();
    let visual = &mut document
        .entities
        .get_mut(&EntityId::new(4))
        .unwrap()
        .authored
        .visual;
    visual.opacity = 0.25;
    visual.rotation = 45.0;
    visual.corner_radius = CornerRadii::uniform(6.0);
    visual.clip_content = true;
    document.normalize_schema_version();
    assert_eq!(evaluate(&document, &context).boxes, before.boxes);
}
