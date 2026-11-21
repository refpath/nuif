//! Per-entity visual properties (RFC 0016).
//!
//! Every field defaults to "no effect" and is omitted from canonical
//! encodings at its default, so documents that use none of them keep their
//! bytes. A document that uses any of them needs envelope version 3.

use super::{Color, Diagnostic, DiagnosticSink, Document, Edges, Entity, EntityKind, ShapeKind};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::ops::{Deref, DerefMut};

/// First document envelope version that carries entity visual properties.
pub const VISUAL_PROPERTIES_SCHEMA_VERSION: u32 = 3;

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes the field by reference"
)]
fn is_true(value: &bool) -> bool {
    *value
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes the field by reference"
)]
fn is_false(value: &bool) -> bool {
    !*value
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes the field by reference"
)]
fn is_unit(value: &f64) -> bool {
    value.to_bits() == 1.0_f64.to_bits()
}

#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "serde skip_serializing_if passes the field by reference"
)]
fn is_zero(value: &f64) -> bool {
    *value == 0.0
}

fn yes() -> bool {
    true
}

fn unit() -> f64 {
    1.0
}

/// Per-entity visual properties.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VisualProperties {
    /// `false`: the entity and its subtree get no layout box, no flow slot,
    /// no paint and no accessibility node.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub visible: bool,
    /// Group opacity in `[0, 1]`: the entity and its descendants composite as
    /// one layer.
    #[serde(default = "unit", skip_serializing_if = "is_unit")]
    pub opacity: f64,
    /// Degrees, clockwise-positive in y-down space, in `(-180, 180]`, about
    /// the layout-box centre; applied after layout and never moves boxes.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub rotation: f64,
    #[serde(default, skip_serializing_if = "CornerRadii::is_zero")]
    pub corner_radius: CornerRadii,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stroke: Option<Stroke>,
    /// Clip descendants to this entity's shape (not its own stroke).
    #[serde(default, skip_serializing_if = "is_false")]
    pub clip_content: bool,
}

impl Default for VisualProperties {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl VisualProperties {
    const DEFAULT: Self = Self {
        visible: true,
        opacity: 1.0,
        rotation: 0.0,
        corner_radius: CornerRadii {
            top_left: 0.0,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: 0.0,
        },
        stroke: None,
        clip_content: false,
    };

    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::DEFAULT
    }
}

/// Stores non-default visual properties without increasing every entity's
/// inline allocation. Its wire representation is the visual property record.
#[derive(Clone, Debug, Default)]
pub struct AuthoredVisual(Option<Box<VisualProperties>>);

impl AuthoredVisual {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self.deref().is_default()
    }
}

impl From<VisualProperties> for AuthoredVisual {
    fn from(visual: VisualProperties) -> Self {
        Self((!visual.is_default()).then(|| Box::new(visual)))
    }
}

impl Deref for AuthoredVisual {
    type Target = VisualProperties;

    fn deref(&self) -> &VisualProperties {
        self.0.as_deref().unwrap_or(&VisualProperties::DEFAULT)
    }
}

impl DerefMut for AuthoredVisual {
    fn deref_mut(&mut self) -> &mut VisualProperties {
        self.0.get_or_insert_with(Box::default)
    }
}

impl PartialEq for AuthoredVisual {
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl Serialize for AuthoredVisual {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.deref().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for AuthoredVisual {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        VisualProperties::deserialize(deserializer).map(Self::from)
    }
}

/// Circular corner radii in CSS pixels, in CSS corner order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CornerRadii {
    pub top_left: f64,
    pub top_right: f64,
    pub bottom_right: f64,
    pub bottom_left: f64,
}

impl CornerRadii {
    #[must_use]
    pub fn uniform(radius: f64) -> Self {
        Self {
            top_left: radius,
            top_right: radius,
            bottom_right: radius,
            bottom_left: radius,
        }
    }

    #[must_use]
    pub fn is_zero(&self) -> bool {
        self == &Self::default()
    }

    fn values(self) -> [f64; 4] {
        [
            self.top_left,
            self.top_right,
            self.bottom_right,
            self.bottom_left,
        ]
    }
}

/// One solid stroke. It never affects layout and paints above the
/// entity's children.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stroke {
    pub color: Color,
    /// Finite and non-negative; zero paints nothing but is retained.
    pub width: f64,
    pub align: StrokeAlign,
    /// Per-side widths for box geometry, in top/right/bottom/left order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sides: Option<Edges>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrokeAlign {
    Inside,
    Center,
    Outside,
}

/// Radii resolved for a `width × height` box: when adjacent radii exceed a
/// side, all radii scale by the same factor (CSS Backgrounds 3 §5.5).
#[must_use]
pub fn resolve_corner_radii(radii: CornerRadii, width: f64, height: f64) -> CornerRadii {
    let pairs = [
        (radii.top_left + radii.top_right, width),
        (radii.top_right + radii.bottom_right, height),
        (radii.bottom_right + radii.bottom_left, width),
        (radii.bottom_left + radii.top_left, height),
    ];
    let factor = pairs
        .iter()
        .filter(|(sum, _)| *sum > 0.0)
        .map(|(sum, side)| side.max(0.0) / sum)
        .fold(1.0_f64, f64::min);
    if factor >= 1.0 {
        return radii;
    }
    CornerRadii {
        top_left: radii.top_left * factor,
        top_right: radii.top_right * factor,
        bottom_right: radii.bottom_right * factor,
        bottom_left: radii.bottom_left * factor,
    }
}

/// Whether any entity uses a visual property.
#[must_use]
pub fn uses_visual_properties(document: &Document) -> bool {
    document
        .entities
        .values()
        .any(|entity| !entity.authored.visual.is_default())
}

fn radius_allowed(kind: &EntityKind) -> bool {
    !matches!(
        kind,
        EntityKind::Shape(ShapeKind::Ellipse | ShapeKind::Path) | EntityKind::Text
    )
}

pub(super) fn validate_visual(entity: &Entity, diagnostics: &mut Vec<Diagnostic>) {
    let visual = &entity.authored.visual;
    let error = |code: &str, message: &str| Diagnostic::error(code, message, Some(entity.id));
    let mut numbers = vec![visual.opacity, visual.rotation];
    numbers.extend(visual.corner_radius.values());
    if let Some(stroke) = &visual.stroke {
        numbers.push(stroke.width);
        if let Some(sides) = stroke.sides {
            numbers.extend([sides.top, sides.right, sides.bottom, sides.left]);
        }
        numbers.extend(
            [
                stroke.color.red,
                stroke.color.green,
                stroke.color.blue,
                stroke.color.alpha,
            ]
            .map(f64::from),
        );
    }
    if numbers.iter().any(|number| !number.is_finite()) {
        diagnostics.push_capped(error(
            "MODEL_NON_FINITE_NUMBER",
            "visual property values must be finite",
        ));
        return;
    }
    if !(0.0..=1.0).contains(&visual.opacity) {
        diagnostics.push_capped(error(
            "VISUAL_OPACITY_OUT_OF_RANGE",
            "opacity must be within [0, 1]",
        ));
    }
    if visual.rotation <= -180.0 || visual.rotation > 180.0 {
        diagnostics.push_capped(error(
            "VISUAL_ROTATION_OUT_OF_RANGE",
            "rotation must be within (-180, 180] degrees",
        ));
    }
    if visual
        .corner_radius
        .values()
        .iter()
        .any(|radius| *radius < 0.0)
    {
        diagnostics.push_capped(error(
            "VISUAL_CORNER_RADIUS_NEGATIVE",
            "corner radii must be non-negative",
        ));
    }
    if !visual.corner_radius.is_zero() && !radius_allowed(&entity.kind) {
        diagnostics.push_capped(error(
            "VISUAL_CORNER_RADIUS_KIND_INVALID",
            "corner radii apply to boxes and rectangles, not ellipses, paths or text",
        ));
    }
    if let Some(stroke) = &visual.stroke {
        if stroke.width < 0.0
            || stroke.sides.is_some_and(|sides| {
                [sides.top, sides.right, sides.bottom, sides.left]
                    .into_iter()
                    .any(|width| width < 0.0)
            })
        {
            diagnostics.push_capped(error(
                "VISUAL_STROKE_WIDTH_NEGATIVE",
                "stroke width must be non-negative",
            ));
        }
        let channels = [
            stroke.color.red,
            stroke.color.green,
            stroke.color.blue,
            stroke.color.alpha,
        ];
        if channels
            .iter()
            .any(|channel| !(0.0..=1.0).contains(channel))
        {
            diagnostics.push_capped(error(
                "VISUAL_STROKE_COLOR_OUT_OF_RANGE",
                "stroke colour channels must be within [0, 1]",
            ));
        }
        if stroke.sides.is_some() && !radius_allowed(&entity.kind) {
            diagnostics.push_capped(error(
                "VISUAL_STROKE_KIND_INVALID",
                "per-side strokes require box geometry",
            ));
        } else if entity.kind == EntityKind::Text {
            diagnostics.push_capped(error(
                "VISUAL_STROKE_KIND_INVALID",
                "text strokes are outside RFC 0016",
            ));
        }
    }
}
