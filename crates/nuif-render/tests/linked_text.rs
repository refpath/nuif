//! RFC 0017 text metrics and CPU preview for linked faces and styled runs.

use nuif_core::{
    Asset, AssetId, AssetKind, AssetPortability, Color, ColorSpace, Document, Entity, EntityId,
    EntityKind, FontAsset, FontFaceName, LineHeightRule, LineHeightSnap, TextAlign, TextContent,
    TextLength, TextStyle, TextVerticalAlign,
};
use nuif_layout::{EvaluationContext, evaluate};
use nuif_render::{DrawCommand, RenderTarget, build_scene, render_cpu};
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
fn name_only_face_renders_with_attributed_preview_font() {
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
    let [DrawCommand::Text { run, position, .. }] = scene.commands.as_slice() else {
        panic!("expected one linked-font preview run");
    };
    assert_eq!(run.font.family, "Noto Sans");
    assert_eq!(run.text, "Hello");
    assert!(run.glyphs.iter().all(|glyph| glyph.glyph_id != 0));
    assert_eq!(position.letter_spacing, -0.24);
    assert!(scene.fidelity.iter().any(|entry| entry.pointer
        == format!("/entities/{LABEL}/authored/text")
        && matches!(entry.status, nuif_core::Fidelity::Approximated { .. })));
    let raster = render_cpu(
        &scene,
        RenderTarget {
            width: 200,
            height: 100,
            scale_factor: 1.0,
        },
    )
    .unwrap();
    assert!(
        raster
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .any(|pixel| pixel[0] < 128)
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

#[test]
fn styled_text_offsets_and_spacing_reach_the_raster() {
    let mut text = pinned(None);
    text.line_height = Some(12.0);
    text.style.align = TextAlign::Right;
    text.style.vertical_align = TextVerticalAlign::Bottom;
    text.style.letter_spacing = TextLength::Px(5.0);
    let mut document = document(text, None);
    let authored = &mut document.entities.get_mut(&LABEL).unwrap().authored;
    authored.width = nuif_core::SizeIntent::Fixed(40.0);
    authored.height = nuif_core::SizeIntent::Fixed(20.0);
    let context = context();
    let layout = evaluate(&document, &context);
    let scene = build_scene(&document, &layout, &context).unwrap();
    let raster = render_cpu(
        &scene,
        RenderTarget {
            width: 40,
            height: 20,
            scale_factor: 1.0,
        },
    )
    .unwrap();
    let pixel = |x: usize, y: usize| raster.rgba[(y * 40 + x) * 4];
    assert_eq!(pixel(10, 3), 255);
    assert_eq!(pixel(12, 10), 0);
    assert_eq!(pixel(22, 10), 255);
    assert_eq!(pixel(27, 10), 0);
}

#[test]
fn word_wrapping_uses_the_resolved_width_for_layout_and_raster_lines() {
    let mut text = pinned(None);
    text.content = "AA BB CCCC".to_owned();
    text.style.wrap = nuif_core::TextWrap::Word;
    let mut document = document(text, None);
    document.entities.get_mut(&LABEL).unwrap().authored.width = nuif_core::SizeIntent::Fixed(25.0);
    let context = context();
    let layout = evaluate(&document, &context);
    assert_eq!(layout.boxes[&LABEL].height, 30.0);
    let scene = build_scene(&document, &layout, &context).unwrap();
    let lines: Vec<_> = scene
        .commands
        .iter()
        .filter_map(|command| match command {
            DrawCommand::Text { rect, run, .. } => Some((run.text.as_str(), rect.y)),
            _ => None,
        })
        .collect();
    assert_eq!(lines, [("AA", 0.0), ("BB", 10.0), ("CCCC", 20.0)]);
    let raster = render_cpu(
        &scene,
        RenderTarget {
            width: 40,
            height: 40,
            scale_factor: 1.0,
        },
    )
    .unwrap();
    let pixel = |x: usize, y: usize| raster.rgba[(y * 40 + x) * 4];
    for y in [2, 12, 22] {
        assert_eq!(pixel(2, y), 0);
    }
    assert_eq!(pixel(28, 22), 255);
    assert_eq!(pixel(2, 32), 255);
}
