//! Linked (name-identified) fonts and text style (RFC 0017).
//!
//! A text either requests exact font bytes (`font_sha256`) or, with no digest,
//! requests the face declared on its `font_asset`. Every style field defaults
//! to today's profile-0 behaviour and is omitted at its default, so legacy
//! texts keep their bytes. A document that uses any of this needs envelope
//! version 4.

use super::{
    AssetKind, Color, ColorSpace, Diagnostic, DiagnosticSink, Document, Entity, TextContent,
};
use serde::{Deserialize, Serialize};
use std::fmt;

/// First document envelope version that carries linked fonts or text style.
pub const TEXT_STYLE_SCHEMA_VERSION: u32 = 4;

/// Declared name identity of a font face.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FontFaceName {
    /// Typographic family as the source names it.
    pub family: String,
    /// Source style or subfamily name, verbatim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// `1..=1000`, only when the source declares it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slant: Option<FontSlant>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub postscript_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl fmt::Display for FontFaceName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.style {
            Some(style) => write!(formatter, "{} {style}", self.family),
            None => write!(formatter, "{}", self.family),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontSlant {
    Upright,
    Italic,
    Oblique,
}

/// What a text asks for: exact bytes or a declared face.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontRequest<'a> {
    Digest(&'a str),
    Face(&'a FontFaceName),
}

impl fmt::Display for FontRequest<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Digest(sha256) => write!(formatter, "{sha256}"),
            Self::Face(face) => write!(formatter, "{face}"),
        }
    }
}

/// Line height relative to the font size or from the font's own metrics.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum LineHeightRule {
    /// Percent of the font size.
    Percent(f64),
    /// Ascent plus descent plus line gap of the bound face; estimated when no
    /// bytes are bound.
    FontMetrics,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineHeightSnap {
    #[default]
    None,
    /// Line pitch rounds to whole pixels (ties up); pitches below one pixel stay.
    WholePixel,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LeadingModel {
    /// Profile 0: the first baseline sits at the ascent.
    #[default]
    AscentTop,
    /// Extra pitch splits evenly above and below the glyph box (CSS).
    HalfLeading,
}

/// A length in CSS pixels or in percent of the font size.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "type", content = "value")]
pub enum TextLength {
    Px(f64),
    Percent(f64),
}

impl Default for TextLength {
    fn default() -> Self {
        Self::Px(0.0)
    }
}

impl TextLength {
    /// Resolved pixels for `size`.
    #[must_use]
    pub fn resolve(self, size: f64) -> f64 {
        match self {
            Self::Px(value) => value,
            Self::Percent(value) => size * value / 100.0,
        }
    }

    fn value(self) -> f64 {
        match self {
            Self::Px(value) | Self::Percent(value) => value,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    #[default]
    Start,
    End,
    Left,
    Right,
    Center,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextVerticalAlign {
    #[default]
    Top,
    Middle,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextWrap {
    /// Hard line breaks only (profile 0).
    #[default]
    None,
    /// Word wrapping is intended; evaluation stays no-soft-wrap and reports
    /// `approximated` when a line exceeds the box.
    Word,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextOverflow {
    #[default]
    Clip,
    Visible,
}

/// Text style beyond profile 0. Every field defaults to profile-0 behaviour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TextStyle {
    /// Present exactly when `TextContent.line_height` is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_height_rule: Option<LineHeightRule>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub line_height_snap: LineHeightSnap,
    #[serde(default, skip_serializing_if = "is_default")]
    pub leading: LeadingModel,
    #[serde(default, skip_serializing_if = "is_zero_length")]
    pub letter_spacing: TextLength,
    #[serde(default, skip_serializing_if = "is_default")]
    pub align: TextAlign,
    #[serde(default, skip_serializing_if = "is_default")]
    pub vertical_align: TextVerticalAlign,
    #[serde(default, skip_serializing_if = "is_default")]
    pub wrap: TextWrap,
    #[serde(default, skip_serializing_if = "is_default")]
    pub overflow: TextOverflow,
    /// Glyph colour; absent means opaque black (profile 0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
}

fn is_default<T: Default + PartialEq>(value: &T) -> bool {
    *value == T::default()
}

fn is_zero_length(value: &TextLength) -> bool {
    matches!(value, TextLength::Px(zero) if *zero == 0.0)
}

impl TextStyle {
    #[must_use]
    pub fn is_default(&self) -> bool {
        self == &Self::default()
    }
}

/// Opaque black, the profile-0 glyph colour.
#[must_use]
pub fn black() -> Color {
    Color {
        space: ColorSpace::Srgb,
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 1.0,
    }
}

/// Whether a text uses RFC 0017 features.
#[must_use]
pub fn text_uses_style(text: &TextContent) -> bool {
    text.font_sha256.is_none() || text.line_height.is_none() || !text.style.is_default()
}

/// Whether any text or font asset uses RFC 0017 features.
#[must_use]
pub fn uses_text_style(document: &Document) -> bool {
    document
        .entities
        .values()
        .filter_map(|entity| entity.authored.text.as_ref())
        .any(text_uses_style)
        || document
            .assets
            .values()
            .any(|asset| matches!(&asset.kind, AssetKind::Font(font) if font.face.is_some()))
}

/// Line pitch in pixels for a text whose font metrics (ascent + descent + line
/// gap, in pixels) are `metrics`.
#[must_use]
pub fn resolve_line_height(text: &TextContent, metrics: f64) -> f64 {
    let raw = match (text.line_height, text.style.line_height_rule) {
        (Some(absolute), _) => absolute,
        (None, Some(LineHeightRule::Percent(percent))) => text.size * percent / 100.0,
        (None, Some(LineHeightRule::FontMetrics) | None) => metrics,
    };
    match text.style.line_height_snap {
        LineHeightSnap::WholePixel if raw >= 1.0 => (raw + 0.5).floor(),
        _ => raw,
    }
}

pub(super) fn validate_text_style(entity: &Entity, diagnostics: &mut Vec<Diagnostic>) {
    let Some(text) = &entity.authored.text else {
        return;
    };
    let error = |code: &str, message: &str| Diagnostic::error(code, message, Some(entity.id));
    match (text.line_height, text.style.line_height_rule) {
        (Some(_), Some(_)) | (None, None) => diagnostics.push_capped(error(
            "TEXT_LINE_HEIGHT_AMBIGUOUS",
            "a text declares exactly one of line_height and line_height_rule",
        )),
        (None, Some(LineHeightRule::Percent(percent)))
            if !(percent.is_finite() && percent > 0.0) =>
        {
            diagnostics.push_capped(error(
                "TEXT_LINE_HEIGHT_RULE_INVALID",
                "a percent line height must be finite and positive",
            ));
        }
        _ => {}
    }
    let spacing = text.style.letter_spacing.value();
    if !spacing.is_finite() {
        diagnostics.push_capped(error(
            "MODEL_NON_FINITE_NUMBER",
            "letter spacing must be finite",
        ));
    }
    if let Some(color) = &text.style.color {
        let channels = [color.red, color.green, color.blue, color.alpha];
        if channels
            .iter()
            .any(|channel| !channel.is_finite() || !(0.0..=1.0).contains(channel))
        {
            diagnostics.push_capped(error(
                "TEXT_COLOR_OUT_OF_RANGE",
                "text colour channels must be finite and within [0, 1]",
            ));
        }
        if *color == black() {
            diagnostics.push_capped(error(
                "TEXT_COLOR_NOT_CANONICAL",
                "opaque black is the default text colour and is omitted",
            ));
        }
    }
}
