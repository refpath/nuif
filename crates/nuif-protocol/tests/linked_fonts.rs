//! RFC 0017 linked fonts and text style at the public patch boundary.

use nuif_codec::{CanonicalText, DeterministicCbor, Encoder as _};
use nuif_core::{
    Asset, AssetId, AssetKind, AssetPortability, Color, ColorSpace, Document, Entity, EntityId,
    EntityKind, FontAsset, FontFaceName, LineHeightRule, LineHeightSnap, TextContent,
    TextFontBinding, TextLength, TextStyle, resolve_line_height, resolve_text_font_binding,
};
use nuif_protocol::{ApplyError, Operation, Patch, Transaction, apply_patch_with_inverse};
use std::collections::BTreeMap;

const LABEL: EntityId = EntityId::new(3);
const INTER: AssetId = AssetId::new(0x1a7e);

fn inter() -> Asset {
    Asset {
        schema_version: 1,
        id: INTER,
        name: Some("Inter Regular".to_owned()),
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
    }
}

fn linked_text() -> TextContent {
    TextContent {
        content: "Hello".to_owned(),
        font: "Inter".to_owned(),
        font_sha256: None,
        font_asset: Some(INTER),
        size: 12.0,
        line_height: None,
        style: TextStyle {
            line_height_rule: Some(LineHeightRule::FontMetrics),
            line_height_snap: LineHeightSnap::WholePixel,
            letter_spacing: TextLength::Percent(-2.0),
            ..TextStyle::default()
        },
    }
}

fn document() -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(EntityId::new(2), EntityKind::Container);
    root.children = vec![LABEL];
    document.roots.push(root.id);
    document.entities.insert(root.id, root);
    document
        .entities
        .insert(LABEL, Entity::new(LABEL, EntityKind::Text));
    document
}

fn patch(operations: Vec<Operation>) -> Patch {
    Patch {
        base_revision: None,
        transactions: vec![Transaction { id: 1, operations }],
    }
}

fn refused(text: TextContent, with_asset: bool) -> Vec<String> {
    let mut document = document();
    let mut operations = Vec::new();
    if with_asset {
        operations.push(Operation::SetAsset { asset: inter() });
    }
    operations.push(Operation::SetText {
        entity: LABEL,
        value: Some(text),
    });
    match apply_patch_with_inverse(&mut document, &patch(operations)) {
        Err(ApplyError::InvalidResult { codes }) => codes,
        other => panic!("expected an invalid result, got {other:?}"),
    }
}

#[test]
fn face_requested_text_is_version_four_and_its_inverse_restores_bytes() {
    let mut document = document();
    let text = CanonicalText.encode(&document).unwrap();
    let cbor = DeterministicCbor.encode(&document).unwrap();
    let inverse = apply_patch_with_inverse(
        &mut document,
        &patch(vec![
            Operation::SetAsset { asset: inter() },
            Operation::SetText {
                entity: LABEL,
                value: Some(linked_text()),
            },
        ]),
    )
    .unwrap();
    assert_eq!(document.schema_version, 4);
    let stored = document.entities[&LABEL].authored.text.as_ref().unwrap();
    assert!(matches!(
        resolve_text_font_binding(&document, stored),
        TextFontBinding::LinkedFace { asset: INTER, .. }
    ));
    let decoded = nuif_codec::CanonicalText
        .decode_strict(&CanonicalText.encode(&document).unwrap())
        .unwrap();
    assert_eq!(decoded, document);
    apply_patch_with_inverse(&mut document, &inverse).unwrap();
    assert_eq!(document.schema_version, 1);
    assert_eq!(CanonicalText.encode(&document).unwrap(), text);
    assert_eq!(DeterministicCbor.encode(&document).unwrap(), cbor);
}

#[test]
fn line_height_rules_resolve_with_snapping() {
    let mut text = linked_text();
    assert_eq!(resolve_line_height(&text, 14.4), 14.0);
    text.style.line_height_rule = Some(LineHeightRule::Percent(150.0));
    assert_eq!(resolve_line_height(&text, 14.4), 18.0);
    text.style.line_height_snap = LineHeightSnap::None;
    text.size = 13.0;
    assert_eq!(resolve_line_height(&text, 0.0), 19.5);
}

#[test]
fn invalid_text_identity_and_style_are_refused_atomically() {
    let mut both = linked_text();
    both.line_height = Some(16.0);
    assert_eq!(refused(both, true), ["TEXT_LINE_HEIGHT_AMBIGUOUS"]);

    let mut percent = linked_text();
    percent.style.line_height_rule = Some(LineHeightRule::Percent(0.0));
    assert_eq!(refused(percent, true), ["TEXT_LINE_HEIGHT_RULE_INVALID"]);

    let mut black = linked_text();
    black.style.color = Some(nuif_core::black());
    assert_eq!(refused(black, true), ["TEXT_COLOR_NOT_CANONICAL"]);

    let mut bright = linked_text();
    bright.style.color = Some(Color {
        space: ColorSpace::Srgb,
        red: 2.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    });
    assert_eq!(refused(bright, true), ["TEXT_COLOR_OUT_OF_RANGE"]);

    assert_eq!(refused(linked_text(), false), ["TEXT_FONT_BINDING_INVALID"]);
}
