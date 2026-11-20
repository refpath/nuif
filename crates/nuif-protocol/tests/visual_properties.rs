//! RFC 0016 visual properties at the public patch boundary.

use nuif_codec::{CanonicalText, DeterministicCbor, Encoder as _};
use nuif_core::{
    Color, ColorSpace, CornerRadii, Document, Entity, EntityId, EntityKind, ShapeKind, Stroke,
    StrokeAlign, resolve_corner_radii,
};
use nuif_protocol::{
    ApplyError, Operation, Patch, Transaction, VisualValue, apply_patch_with_inverse,
};

const ROOT: EntityId = EntityId::new(2);
const ELLIPSE: EntityId = EntityId::new(3);
const LABEL: EntityId = EntityId::new(4);

fn document() -> Document {
    let mut document = Document::empty(EntityId::new(1));
    let mut root = Entity::new(ROOT, EntityKind::Container);
    root.children = vec![ELLIPSE, LABEL];
    document.roots.push(ROOT);
    document.entities.insert(ROOT, root);
    document.entities.insert(
        ELLIPSE,
        Entity::new(ELLIPSE, EntityKind::Shape(ShapeKind::Ellipse)),
    );
    document
        .entities
        .insert(LABEL, Entity::new(LABEL, EntityKind::Text));
    document
}

fn set(entity: EntityId, value: VisualValue) -> Patch {
    Patch {
        base_revision: None,
        transactions: vec![Transaction {
            id: 1,
            operations: vec![Operation::SetVisual { entity, value }],
        }],
    }
}

fn black() -> Color {
    Color {
        space: ColorSpace::Srgb,
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    }
}

fn refusal(entity: EntityId, value: VisualValue) -> Vec<String> {
    let mut document = document();
    let before = CanonicalText.encode(&document).unwrap();
    let Err(ApplyError::InvalidResult { codes }) =
        apply_patch_with_inverse(&mut document, &set(entity, value))
    else {
        panic!("expected an invalid result for {value:?}");
    };
    assert_eq!(CanonicalText.encode(&document).unwrap(), before);
    codes
}

#[test]
fn each_property_round_trips_and_its_inverse_restores_exact_bytes() {
    let values = [
        VisualValue::Visible(false),
        VisualValue::Opacity(0.3),
        VisualValue::Rotation(180.0),
        VisualValue::CornerRadius(CornerRadii::uniform(8.0)),
        VisualValue::Stroke(Some(Stroke {
            color: black(),
            width: 2.0,
            align: StrokeAlign::Outside,
        })),
        VisualValue::ClipContent(true),
    ];
    for value in values {
        let mut document = document();
        let text = CanonicalText.encode(&document).unwrap();
        let cbor = DeterministicCbor.encode(&document).unwrap();
        let inverse = apply_patch_with_inverse(&mut document, &set(ROOT, value)).unwrap();
        assert_eq!(document.schema_version, 3, "{value:?}");
        let encoded = String::from_utf8(CanonicalText.encode(&document).unwrap()).unwrap();
        assert!(encoded.contains("\"visual\""), "{value:?}");
        apply_patch_with_inverse(&mut document, &inverse).unwrap();
        assert_eq!(document.schema_version, 1);
        assert_eq!(CanonicalText.encode(&document).unwrap(), text);
        assert_eq!(DeterministicCbor.encode(&document).unwrap(), cbor);
    }
}

#[test]
fn invalid_values_are_refused_atomically_with_their_codes() {
    assert_eq!(
        refusal(ROOT, VisualValue::Opacity(1.5)),
        ["VISUAL_OPACITY_OUT_OF_RANGE"]
    );
    assert_eq!(
        refusal(ROOT, VisualValue::Rotation(-180.0)),
        ["VISUAL_ROTATION_OUT_OF_RANGE"]
    );
    assert_eq!(
        refusal(ROOT, VisualValue::Opacity(f64::NAN)),
        ["MODEL_NON_FINITE_NUMBER"]
    );
    assert_eq!(
        refusal(ROOT, VisualValue::CornerRadius(CornerRadii::uniform(-1.0))),
        ["VISUAL_CORNER_RADIUS_NEGATIVE"]
    );
    assert_eq!(
        refusal(
            ELLIPSE,
            VisualValue::CornerRadius(CornerRadii::uniform(2.0))
        ),
        ["VISUAL_CORNER_RADIUS_KIND_INVALID"]
    );
    let stroke = |width: f64, red: f32| {
        VisualValue::Stroke(Some(Stroke {
            color: Color { red, ..black() },
            width,
            align: StrokeAlign::Inside,
        }))
    };
    assert_eq!(
        refusal(ROOT, stroke(-1.0, 0.0)),
        ["VISUAL_STROKE_WIDTH_NEGATIVE"]
    );
    assert_eq!(
        refusal(ROOT, stroke(1.0, 2.0)),
        ["VISUAL_STROKE_COLOR_OUT_OF_RANGE"]
    );
    assert_eq!(
        refusal(LABEL, stroke(1.0, 0.0)),
        ["VISUAL_STROKE_KIND_INVALID"]
    );
}

#[test]
fn overlapping_corner_radii_scale_proportionally() {
    let resolved = resolve_corner_radii(CornerRadii::uniform(60.0), 100.0, 300.0);
    assert_eq!(resolved, CornerRadii::uniform(50.0));
    let untouched = resolve_corner_radii(CornerRadii::uniform(10.0), 100.0, 100.0);
    assert_eq!(untouched, CornerRadii::uniform(10.0));
}
