//! Token bindings on entity properties (RFC 0019).
//!
//! An entity may bind a property to a token. The binding is authoritative:
//! the property's literal value is the token's value resolved in the
//! entity's effective modes (nearest ancestor-or-self mode selection, else
//! the collection default). Writers keep the literal current with
//! [`Document::refresh_token_bindings`], and validation refuses a stale
//! literal, so equal content has one canonical encoding. Bindings are
//! omitted when empty; any binding needs envelope version 6.

use super::{
    Color, ColorSpace, Diagnostic, DiagnosticSink as _, Document, Entity, EntityId, PropertyValue,
    SizeIntent, TextLength, resolve_token_value, srgb_color_components,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// First document envelope version that carries token bindings.
pub const TOKEN_BINDING_SCHEMA_VERSION: u32 = 6;

/// A property whose value a token supplies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BoundProperty {
    /// `fill`: a colour token.
    Fill,
    /// `text.style.color`: a colour token.
    TextColor,
    /// `visual.stroke.color`: a colour token; the entity has a stroke.
    StrokeColor,
    /// `visual.stroke.width`: a dimension or number token.
    StrokeWidth,
    /// All four `visual.corner_radius` corners.
    CornerRadius,
    /// `visual.opacity`: a number token in `[0, 1]`.
    Opacity,
    /// `visual.visible`: a boolean token.
    Visible,
    /// `layout.gap`.
    Gap,
    PaddingTop,
    PaddingRight,
    PaddingBottom,
    PaddingLeft,
    /// `width` as a fixed length.
    Width,
    /// `height` as a fixed length.
    Height,
    /// `text.size`.
    FontSize,
    /// `text.line_height` (absolute).
    LineHeight,
    /// `text.style.letter_spacing` in pixels.
    LetterSpacing,
    /// `text.content`: a string token.
    TextContent,
}

/// Name of a binding override of `property` (RFC 0018 override lists are
/// ordered by path, then this name).
#[must_use]
pub const fn binding_override_name(property: BoundProperty) -> &'static str {
    match property {
        BoundProperty::Fill => "binding_fill",
        BoundProperty::TextColor => "binding_text_color",
        BoundProperty::StrokeColor => "binding_stroke_color",
        BoundProperty::StrokeWidth => "binding_stroke_width",
        BoundProperty::CornerRadius => "binding_corner_radius",
        BoundProperty::Opacity => "binding_opacity",
        BoundProperty::Visible => "binding_visible",
        BoundProperty::Gap => "binding_gap",
        BoundProperty::PaddingTop => "binding_padding_top",
        BoundProperty::PaddingRight => "binding_padding_right",
        BoundProperty::PaddingBottom => "binding_padding_bottom",
        BoundProperty::PaddingLeft => "binding_padding_left",
        BoundProperty::Width => "binding_width",
        BoundProperty::Height => "binding_height",
        BoundProperty::FontSize => "binding_font_size",
        BoundProperty::LineHeight => "binding_line_height",
        BoundProperty::LetterSpacing => "binding_letter_spacing",
        BoundProperty::TextContent => "binding_text_content",
    }
}

/// A token value converted for a bound property.
#[derive(Clone, Debug, PartialEq)]
enum BoundValue {
    Color(Color),
    Length(f64),
    Boolean(bool),
    Text(String),
}

/// Whether `document` uses token bindings.
#[must_use]
pub fn uses_token_bindings(document: &Document) -> bool {
    document
        .entities
        .values()
        .any(|entity| !entity.authored.token_bindings.is_empty())
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "colour components are stored as f32; token values in [0, 1] round to the nearest f32"
)]
fn color_of(value: &PropertyValue) -> Option<Color> {
    let [red, green, blue, alpha] = srgb_color_components(value)?;
    Some(Color {
        space: ColorSpace::Srgb,
        red: red as f32,
        green: green as f32,
        blue: blue as f32,
        alpha: alpha as f32,
    })
}

fn convert(property: BoundProperty, value: &PropertyValue) -> Option<BoundValue> {
    match property {
        BoundProperty::Fill | BoundProperty::TextColor | BoundProperty::StrokeColor => {
            color_of(value).map(BoundValue::Color)
        }
        BoundProperty::Visible => match value {
            PropertyValue::Boolean(value) => Some(BoundValue::Boolean(*value)),
            _ => None,
        },
        BoundProperty::TextContent => match value {
            PropertyValue::String(value) => Some(BoundValue::Text(value.clone())),
            _ => None,
        },
        BoundProperty::Opacity => match value {
            PropertyValue::Real(value) if value.is_finite() && (0.0..=1.0).contains(value) => {
                Some(BoundValue::Length(*value))
            }
            _ => None,
        },
        _ => match value {
            PropertyValue::Real(value) if value.is_finite() && *value >= 0.0 => {
                Some(BoundValue::Length(*value))
            }
            PropertyValue::Real(value)
                if value.is_finite() && property == BoundProperty::LetterSpacing =>
            {
                Some(BoundValue::Length(*value))
            }
            _ => None,
        },
    }
}

/// The current literal of a bound property, or `None` when the entity
/// cannot carry it (for example a text property on a non-text entity).
fn current(entity: &Entity, property: BoundProperty) -> Option<BoundValue> {
    let authored = &entity.authored;
    let length = BoundValue::Length;
    Some(match property {
        // A missing fill is filled in by a refresh.
        BoundProperty::Fill => authored
            .fill
            .map_or(BoundValue::Boolean(false), BoundValue::Color),
        BoundProperty::TextColor => BoundValue::Color(
            authored
                .text
                .as_ref()?
                .style
                .color
                .unwrap_or_else(super::black),
        ),
        BoundProperty::StrokeColor => BoundValue::Color(authored.visual.stroke?.color),
        BoundProperty::StrokeWidth => length(authored.visual.stroke?.width),
        BoundProperty::CornerRadius => {
            let radii = authored.visual.corner_radius;
            let uniform = [radii.top_right, radii.bottom_right, radii.bottom_left]
                .iter()
                .all(|corner| corner.to_bits() == radii.top_left.to_bits());
            length(if uniform { radii.top_left } else { f64::NAN })
        }
        BoundProperty::Opacity => length(authored.visual.opacity),
        BoundProperty::Visible => BoundValue::Boolean(authored.visual.visible),
        BoundProperty::Gap => length(authored.layout.gap),
        BoundProperty::PaddingTop => length(authored.layout.padding.top),
        BoundProperty::PaddingRight => length(authored.layout.padding.right),
        BoundProperty::PaddingBottom => length(authored.layout.padding.bottom),
        BoundProperty::PaddingLeft => length(authored.layout.padding.left),
        // A bound length is fixed; a refresh makes it so.
        BoundProperty::Width => match authored.width {
            SizeIntent::Fixed(value) => length(value),
            _ => length(f64::NAN),
        },
        BoundProperty::Height => match authored.height {
            SizeIntent::Fixed(value) => length(value),
            _ => length(f64::NAN),
        },
        BoundProperty::FontSize => length(authored.text.as_ref()?.size),
        BoundProperty::LineHeight => length(authored.text.as_ref()?.line_height?),
        BoundProperty::LetterSpacing => match authored.text.as_ref()?.style.letter_spacing {
            TextLength::Px(value) => length(value),
            TextLength::Percent(_) => return None,
        },
        BoundProperty::TextContent => BoundValue::Text(authored.text.as_ref()?.content.clone()),
    })
}

/// Writes `value` into the bound property; the entity can carry it.
fn assign(entity: &mut Entity, property: BoundProperty, value: BoundValue) {
    let authored = &mut entity.authored;
    match (property, value) {
        (BoundProperty::Fill, BoundValue::Color(color)) => authored.fill = Some(color),
        (BoundProperty::TextColor, BoundValue::Color(color)) => {
            if let Some(text) = &mut authored.text {
                text.style.color = (color != super::black()).then_some(color);
            }
        }
        (BoundProperty::StrokeColor, BoundValue::Color(color)) => {
            if let Some(stroke) = &mut authored.visual.stroke {
                stroke.color = color;
            }
        }
        (BoundProperty::StrokeWidth, BoundValue::Length(value)) => {
            if let Some(stroke) = &mut authored.visual.stroke {
                stroke.width = value;
            }
        }
        (BoundProperty::CornerRadius, BoundValue::Length(value)) => {
            authored.visual.corner_radius = super::CornerRadii::uniform(value);
        }
        (BoundProperty::Opacity, BoundValue::Length(value)) => authored.visual.opacity = value,
        (BoundProperty::Visible, BoundValue::Boolean(value)) => authored.visual.visible = value,
        (BoundProperty::Gap, BoundValue::Length(value)) => authored.layout.gap = value,
        (BoundProperty::PaddingTop, BoundValue::Length(value)) => {
            authored.layout.padding.top = value;
        }
        (BoundProperty::PaddingRight, BoundValue::Length(value)) => {
            authored.layout.padding.right = value;
        }
        (BoundProperty::PaddingBottom, BoundValue::Length(value)) => {
            authored.layout.padding.bottom = value;
        }
        (BoundProperty::PaddingLeft, BoundValue::Length(value)) => {
            authored.layout.padding.left = value;
        }
        (BoundProperty::Width, BoundValue::Length(value)) => {
            authored.width = SizeIntent::Fixed(value);
        }
        (BoundProperty::Height, BoundValue::Length(value)) => {
            authored.height = SizeIntent::Fixed(value);
        }
        (BoundProperty::FontSize, BoundValue::Length(value)) => {
            if let Some(text) = &mut authored.text {
                text.size = value;
            }
        }
        (BoundProperty::LineHeight, BoundValue::Length(value)) => {
            if let Some(text) = &mut authored.text {
                text.line_height = Some(value);
            }
        }
        (BoundProperty::LetterSpacing, BoundValue::Length(value)) => {
            if let Some(text) = &mut authored.text {
                text.style.letter_spacing = TextLength::Px(value);
            }
        }
        (BoundProperty::TextContent, BoundValue::Text(value)) => {
            if let Some(text) = &mut authored.text {
                text.content = value;
            }
        }
        _ => {}
    }
}

/// Mode of every collection at `entity`.
fn modes_at(document: &Document, entity: EntityId) -> BTreeMap<EntityId, EntityId> {
    document
        .token_collections
        .keys()
        .filter_map(|collection| {
            Some((
                *collection,
                document.effective_token_mode(entity, *collection)?,
            ))
        })
        .collect()
}

fn resolve(
    document: &Document,
    entity: EntityId,
    property: BoundProperty,
    token: EntityId,
) -> Result<BoundValue, &'static str> {
    let value = resolve_token_value(document, token, &modes_at(document, entity))
        .map_err(|_| "TOKEN_BINDING_MISSING")?;
    convert(property, value).ok_or("TOKEN_BINDING_TYPE_MISMATCH")
}

impl Document {
    /// Sets every bound property to its token's value in the entity's
    /// effective modes. Bindings that do not resolve, or whose entity
    /// cannot carry the property, are left for validation to report.
    pub fn refresh_token_bindings(&mut self) {
        if !uses_token_bindings(self) {
            return;
        }
        let mut updates = Vec::new();
        for entity in self.entities.values() {
            for (property, token) in &entity.authored.token_bindings {
                if current(entity, *property).is_some()
                    && let Ok(value) = resolve(self, entity.id, *property, *token)
                {
                    updates.push((entity.id, *property, value));
                }
            }
        }
        for (id, property, value) in updates {
            if let Some(entity) = self.entities.get_mut(&id) {
                assign(entity, property, value);
            }
        }
    }
}

fn same(left: &BoundValue, right: &BoundValue) -> bool {
    match (left, right) {
        (BoundValue::Length(left), BoundValue::Length(right)) => left.to_bits() == right.to_bits(),
        (BoundValue::Color(left), BoundValue::Color(right)) => {
            [left.red, left.green, left.blue, left.alpha]
                .iter()
                .zip([right.red, right.green, right.blue, right.alpha])
                .all(|(left, right)| left.to_bits() == right.to_bits())
        }
        _ => left == right,
    }
}

/// Bindings whose literal does not equal their token's value in the
/// entity's modes, or that cannot apply, in entity then property order.
#[must_use]
pub fn stale_token_bindings(document: &Document) -> Vec<(EntityId, BoundProperty)> {
    let mut stale = Vec::new();
    for entity in document.entities.values() {
        for (property, token) in &entity.authored.token_bindings {
            let fresh = current(entity, *property).is_some_and(|literal| {
                resolve(document, entity.id, *property, *token)
                    .is_ok_and(|value| same(&value, &literal))
            });
            if !fresh {
                stale.push((entity.id, *property));
            }
        }
    }
    stale
}

/// Validates every token binding (RFC 0019).
pub(super) fn validate_token_bindings(document: &Document, diagnostics: &mut Vec<Diagnostic>) {
    for entity in document.entities.values() {
        for (property, token) in &entity.authored.token_bindings {
            let Some(literal) = current(entity, *property) else {
                diagnostics.push_capped(Diagnostic::error(
                    "TOKEN_BINDING_TARGET_INVALID",
                    format!(
                        "{} cannot carry a bound {property:?} (missing text, stroke, fixed size or uniform radii)",
                        entity.id
                    ),
                    Some(entity.id),
                ));
                continue;
            };
            match resolve(document, entity.id, *property, *token) {
                Err(code) => diagnostics.push_capped(Diagnostic::error(
                    code,
                    format!("token {token} does not supply a value for {property:?}"),
                    Some(entity.id),
                )),
                Ok(value) if !same(&value, &literal) => {
                    diagnostics.push_capped(Diagnostic::error(
                        "TOKEN_BINDING_STALE",
                        format!(
                            "{property:?} differs from token {token} in the entity's modes; refresh the bindings"
                        ),
                        Some(entity.id),
                    ));
                }
                Ok(_) => {}
            }
        }
    }
}
