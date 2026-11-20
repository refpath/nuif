//! RFC 0017 text in layout and render: name-only faces estimate in layout and
//! draw nothing; text colour reaches the draw command; unrendered style is
//! reported.

use nuif_core::{
    Asset, AssetId, AssetKind, AssetPortability, Color, ColorSpace, Document, Entity, EntityId,
    EntityKind, FontAsset, FontFaceName, LineHeightRule, LineHeightSnap, TextContent, TextLength,
    TextStyle,
};
use nuif_layout::{EvaluationContext, evaluate};
use nuif_render::{DrawCommand, build_scene};
use std::collections::BTreeMap;

const LABEL: EntityId = EntityId::new(3);

fn document(text: TextContent, asset: Option<Asset>) -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(EntityId::new(2), EntityKind::Container);
    root.children = vec![LABEL];
    let mut label = Entity::new(LABEL, EntityKind::Text);
    label.authored.text = Some(text);
    document.roots.push(root.id);
    document.entities.insert(root.id, root);
    document.entities.insert(LABEL, label);
    if let Some(asset) = asset {
        document.assets.insert(asset.id, asset);
    }
    document.normalize_schema_version();
    document
}

fn linked() -> (TextContent, Asset) {
    let id = AssetId::new(0x1a7e);
    let asset = Asset {
        schema_version: 1,
        id,
        name: None,
        resource: None,
        portability: AssetPortability::Linked,
        kind: AssetKind::Font(FontAsset {
            face_index: 0,
            decoder_profile: String::new(),
            names: Vec::new(),
            axes: BTreeMap::new(),
            features: BTreeMap::new(),
            coverage: Vec::new(),
            policy_evidence: BTreeMap::new(),
            face: Some(FontFaceName {
                family: "Inter".to_owned(),
                style: Some("Regular".to_owned()),
                weight: None,
                slant: None,
                postscript_name: None,
                version: None,
            }),
        }),
    };
    let text = TextContent {
        content: "Hello".to_owned(),
        font: "Inter".to_owned(),
        font_sha256: None,
        font_asset: Some(id),
        size: 12.0,
        line_height: None,
        style: TextStyle {
            line_height_rule: Some(LineHeightRule::FontMetrics),
            line_height_snap: LineHeightSnap::WholePixel,
            letter_spacing: TextLength::Percent(-2.0),
            ..TextStyle::default()
        },
    };
    (text, asset)
}

fn pinned(color: Option<Color>) -> TextContent {
    TextContent {
        content: "Hi".to_owned(),
        font: nuif_text::PINNED_FONT_NAME.to_owned(),
        font_sha256: Some(nuif_text::PINNED_FONT_SHA256.to_owned()),
        font_asset: None,
        size: 10.0,
        line_height: Some(10.0),
        style: TextStyle {
            color,
            ..TextStyle::default()
        },
    }
}

fn context() -> EvaluationContext {
    let mut context = EvaluationContext::viewport(200.0, 100.0);
    context
        .font_hashes
        .insert(nuif_text::PINNED_FONT_SHA256.to_owned());
    context
}

#[test]
fn name_only_faces_estimate_layout_and_draw_nothing() {
    let (text, asset) = linked();
    let document = document(text, Some(asset));
    let layout = evaluate(&document, &context());
    let codes: Vec<&str> = layout
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert!(codes.contains(&"TEXT_FONT_LINKED"), "{codes:?}");
    assert!(codes.contains(&"TEXT_LINE_HEIGHT_ESTIMATED"), "{codes:?}");
    let label = layout.boxes[&LABEL];
    // 5 characters × 12 × 0.6 − 2 % of 12 per character; 1.2 em snapped to 14.
    assert!((label.width - (36.0 - 1.2)).abs() < 1e-9, "{}", label.width);
    assert_eq!(label.height, 14.0);
    let scene = build_scene(&document, &layout, &context()).unwrap();
    assert!(
        scene
            .commands
            .iter()
            .all(|command| !matches!(command, DrawCommand::Text { .. }))
    );
    assert!(
        scene.fidelity.iter().any(|entry| entry.pointer
            == format!("/entities/{LABEL}/authored/text/style/letter_spacing"))
    );
}

#[test]
fn text_colour_reaches_the_draw_command() {
    let red = Color {
        space: ColorSpace::Srgb,
        red: 1.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    };
    let document = document(pinned(Some(red)), None);
    let layout = evaluate(&document, &context());
    let scene = build_scene(&document, &layout, &context()).unwrap();
    let color = scene
        .commands
        .iter()
        .find_map(|command| match command {
            DrawCommand::Text { color, .. } => Some(*color),
            _ => None,
        })
        .expect("a text command");
    assert_eq!(color, nuif_render::Color::from(red));
}
