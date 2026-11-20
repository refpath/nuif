//! `nuif-figcraft-nodes-0`: `FigCraft` layer trees of frames (freeform or stack
//! auto layout), rectangles, ellipses and plain single-style text with linked
//! fonts (RFC 0017), with fixed, hug or fill sizing and at most one solid fill.
//! Other layer types are carried as opaque `Unknown` entities that plans never
//! change. Identity lives in each layer's `pluginData["nuif.id"]`.

use crate::plan::CommandStep;
use crate::{AdapterError, HostOptions, derived_id, host_report};
use nuif_adapter::{
    CorrespondenceTarget, FidelityEntry, HostAdapterReport, HostCorrespondenceRecord, HostDirection,
};
use nuif_core::{
    Align, Asset, AssetId, AssetKind, AssetPortability, Color, ColorSpace, CornerRadii, Document,
    Edges, Entity, EntityId, EntityKind, Fidelity, FlowDirection, FontAsset, FontFaceName,
    LayoutFamily, LeadingModel, LineHeightRule, LineHeightSnap, OpaqueEncoding, OpaquePayload,
    Point, Severity, ShapeKind, SizeIntent, Stroke, StrokeAlign, TextAlign, TextContent,
    TextLength, TextOverflow, TextStyle, TextVerticalAlign, TextWrap, UnknownKind, validate,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub const NODES_PROFILE_NAME: &str = "nuif-figcraft-nodes-0";
/// `pluginData` key that holds a layer's NUIF entity id.
pub const NUIF_ID_KEY: &str = "nuif.id";
/// Namespace of opaque `Unknown` entities that carry unsupported layer types.
pub const OPAQUE_NAMESPACE: &str = "org.figcraft.node";
pub const MAX_NODE_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_NODES: usize = 8_192;
const PLAN_NODE_PREFIX: &str = "nuif-plan:node:";

/// Root layers as returned by `node.get`, in page order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeSnapshot {
    pub roots: Vec<Value>,
}

/// Persistent mapping from `FigCraft` layer ids to NUIF entity ids.
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct NodeCorrespondence {
    pub document: Option<EntityId>,
    pub nodes: BTreeMap<String, EntityId>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedNodes {
    pub document: Document,
    pub correspondence: NodeCorrespondence,
    /// Host layers whose `nuif.id` is absent, malformed or duplicated; plans
    /// write their (re)assigned id.
    pub repaired: Vec<String>,
    pub report: HostAdapterReport,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodePlan {
    pub steps: Vec<CommandStep>,
    pub planned_correspondence: NodeCorrespondence,
    /// Step index and placeholder host id of every created layer.
    pub created: Vec<(usize, String)>,
    pub report: HostAdapterReport,
}

/// Parses a bounded node snapshot: a `{"roots": [...]}` object, one
/// `node.get` result, or an array of them.
///
/// # Errors
///
/// Rejects oversized and malformed input.
pub fn parse_node_snapshot(bytes: &[u8]) -> Result<NodeSnapshot, AdapterError> {
    if bytes.len() > MAX_NODE_SNAPSHOT_BYTES {
        return Err(AdapterError::SnapshotTooLarge);
    }
    let value: Value = serde_json::from_slice(bytes)
        .map_err(|error| AdapterError::SnapshotSyntax(error.to_string()))?;
    Ok(match value {
        Value::Object(ref object) if object.contains_key("roots") => serde_json::from_value(value)
            .map_err(|error| AdapterError::SnapshotSyntax(error.to_string()))?,
        Value::Array(roots) => NodeSnapshot { roots },
        root => NodeSnapshot { roots: vec![root] },
    })
}

fn host_id(node: &Value) -> Result<String, AdapterError> {
    node.get("id")
        .and_then(|id| {
            id.as_u64()
                .map(|id| id.to_string())
                .or_else(|| id.as_str().map(str::to_owned))
        })
        .ok_or_else(|| AdapterError::InvalidSnapshot("a layer has no id".to_owned()))
}

fn node_type(node: &Value) -> &str {
    node.get("type").and_then(Value::as_str).unwrap_or("")
}

fn children(node: &Value) -> &[Value] {
    node.get("children")
        .and_then(Value::as_array)
        .map_or(&[], Vec::as_slice)
}

fn supported_type(kind: &str) -> bool {
    matches!(kind, "FRAME" | "RECTANGLE" | "ELLIPSE")
}

fn layout_mode(node: &Value) -> &str {
    node.pointer("/layout/mode")
        .and_then(Value::as_str)
        .unwrap_or("none")
}

struct Walked<'a> {
    node: &'a Value,
    id: String,
    parent: Option<String>,
    /// Whether the parent lays this layer out (stack auto layout).
    in_flow: bool,
}

fn walk<'a>(
    node: &'a Value,
    parent: Option<&Value>,
    out: &mut Vec<Walked<'a>>,
) -> Result<(), AdapterError> {
    if out.len() >= MAX_NODES {
        return Err(AdapterError::InvalidSnapshot(format!(
            "more than {MAX_NODES} layers"
        )));
    }
    let id = host_id(node)?;
    let parent_id = parent.map(host_id).transpose()?;
    let in_flow = parent.is_some_and(|parent| {
        matches!(layout_mode(parent), "vertical" | "horizontal")
            && node.get("absolute").and_then(Value::as_bool) != Some(true)
    });
    out.push(Walked {
        node,
        id,
        parent: parent_id,
        in_flow,
    });
    if supported_type(node_type(node)) {
        for child in children(node) {
            walk(child, Some(node), out)?;
        }
    }
    Ok(())
}

fn hex_color(text: &str) -> Option<Color> {
    let hex = text.strip_prefix('#')?;
    if !matches!(hex.len(), 6 | 8) || !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let channel = |index: usize| {
        u8::from_str_radix(&hex[index..index + 2], 16)
            .ok()
            .map(|byte| f32::from(byte) / 255.0)
    };
    Some(Color {
        space: ColorSpace::Srgb,
        red: channel(0)?,
        green: channel(2)?,
        blue: channel(4)?,
        alpha: if hex.len() == 8 { channel(6)? } else { 1.0 },
    })
}

fn color_hex(color: &Color) -> Option<String> {
    let byte = |component: f32| {
        let scaled = (component * 255.0).round();
        if !(0.0..=255.0).contains(&scaled) {
            return None;
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "the value is a rounded integer checked to lie in 0..=255"
        )]
        let byte = scaled as u8;
        ((f32::from(byte) / 255.0).to_bits() == component.to_bits()).then_some(byte)
    };
    let (r, g, b, a) = (
        byte(color.red)?,
        byte(color.green)?,
        byte(color.blue)?,
        byte(color.alpha)?,
    );
    Some(if a == 255 {
        format!("#{r:02X}{g:02X}{b:02X}")
    } else {
        format!("#{r:02X}{g:02X}{b:02X}{a:02X}")
    })
}

fn sizing(node: &Value, axis: &str, length: &str) -> Option<SizeIntent> {
    match node
        .pointer(&format!("/sizing/{axis}"))
        .and_then(Value::as_str)
    {
        Some("hug") => Some(SizeIntent::Auto),
        Some("fill") => Some(SizeIntent::Fill),
        Some("fixed") | None => node
            .get(length)
            .and_then(Value::as_f64)
            .map(SizeIntent::Fixed),
        Some(_) => None,
    }
}

fn number(node: &Value, pointer: &str) -> f64 {
    node.pointer(pointer).and_then(Value::as_f64).unwrap_or(0.0)
}

/// Properties outside the profile on a supported layer.
fn unsupported_properties(node: &Value) -> Vec<(&'static str, String)> {
    let mut found = Vec::new();
    let mut flag = |name: &'static str, present: bool, reason: &str| {
        if present {
            found.push((name, reason.to_owned()));
        }
    };
    flag(
        "rotation",
        node.get("rotation")
            .and_then(Value::as_f64)
            .is_some_and(|value| value.to_bits() != 0.0_f64.to_bits()),
        "rotation is outside profile 0",
    );
    flag(
        "cornerSmoothing",
        node.get("cornerSmoothing")
            .and_then(Value::as_f64)
            .is_some_and(|value| value != 0.0),
        "corner smoothing is outside RFC 0016",
    );
    flag(
        "effects",
        node.get("effects")
            .and_then(Value::as_array)
            .is_some_and(|effects| !effects.is_empty()),
        "effects are outside profile 0",
    );
    flag(
        "blend",
        node.get("blend")
            .and_then(Value::as_str)
            .is_some_and(|blend| blend != "normal" && blend != "passThrough"),
        "blend modes are outside profile 0",
    );
    for key in ["minWidth", "maxWidth", "minHeight", "maxHeight"] {
        let present = node.get(key).is_some_and(|value| !value.is_null());
        if present {
            found.push(("size limits", format!("{key} is outside profile 0")));
        }
    }
    if node_type(node) == "FRAME" {
        let mode = layout_mode(node);
        if mode == "grid" {
            found.push((
                "layout",
                "grid auto layout is not mapped by this profile".to_owned(),
            ));
        }
        if node.pointer("/layout/wrap").and_then(Value::as_bool) == Some(true) {
            found.push((
                "layout",
                "wrapping auto layout is outside profile 0".to_owned(),
            ));
        }
        if node
            .pointer("/layout/mainAlign")
            .and_then(Value::as_str)
            .is_some_and(|align| align != "min")
        {
            found.push((
                "layout",
                "main-axis distribution is outside profile 0".to_owned(),
            ));
        }
        if node.pointer("/layout/crossAlign").and_then(Value::as_str) == Some("baseline") {
            found.push((
                "layout",
                "baseline alignment is outside profile 0".to_owned(),
            ));
        }
    }
    found
}

/// Authored content of an opaque layer: the node without its id,
/// `pluginData` and the geometry `FigCraft` resolves from layout (position,
/// absolute bounds, and hug- or fill-sized lengths), recursively.
fn opaque_payload(node: &Value) -> Value {
    let mut payload = node.clone();
    if let Some(object) = payload.as_object_mut() {
        for key in ["id", "pluginData", "x", "y", "absoluteBounds"] {
            object.remove(key);
        }
        for (axis, length) in [("horizontal", "width"), ("vertical", "height")] {
            let fixed = node
                .pointer(&format!("/sizing/{axis}"))
                .and_then(Value::as_str)
                .is_none_or(|sizing| sizing == "fixed");
            if !fixed {
                object.remove(length);
            }
        }
        if let Some(Value::Array(children)) = object.get_mut("children") {
            for child in children.iter_mut() {
                *child = opaque_payload(child);
            }
        }
    }
    payload
}

/// Keys a plain text layer may carry; any other key keeps it opaque.
const TEXT_KEYS: &[&str] = &[
    "id",
    "name",
    "type",
    "characters",
    "fontFamily",
    "fontStyle",
    "fontSize",
    "lineHeight",
    "letterSpacing",
    "textAlign",
    "textAutoResize",
    "fills",
    "width",
    "height",
    "x",
    "y",
    "sizing",
    "constraints",
    "absoluteBounds",
    "pluginData",
    "visible",
    "opacity",
    "absolute",
    "overrides",
];

/// Stable id of the linked font asset for one face.
#[must_use]
pub fn face_asset_id(face: &FontFaceName) -> AssetId {
    let key = format!("{}\0{}", face.family, face.style.as_deref().unwrap_or(""));
    AssetId::new(derived_id("font-face", &key).0)
}

fn number_or_text(value: &Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
        .filter(|number: &f64| number.is_finite())
}

/// Text properties `node.get` does not report, so an imported text cannot
/// show them and a plan cannot verify them.
pub const UNOBSERVED_TEXT_PROPERTIES: &str =
    "vertical alignment, letter case, paragraph spacing and indent, and OpenType features";

fn percent(text: &str) -> Option<f64> {
    text.strip_suffix('%')
        .and_then(|number| number.trim().parse::<f64>().ok())
        .filter(|number| number.is_finite())
}

/// Maps a plain single-style text layer (RFC 0017) or explains why not.
#[expect(
    clippy::too_many_lines,
    reason = "one key-by-key mapping keeps every refusal next to the key it concerns"
)]
fn plain_text(node: &Value) -> Result<(TextContent, FontFaceName), String> {
    let object = node.as_object().ok_or("text layer is not an object")?;
    if let Some(key) = object.keys().find(|key| !TEXT_KEYS.contains(&key.as_str())) {
        return Err(format!("text key {key} is outside the profile"));
    }
    // FigCraft records an edited text as `overrides: ["characters"]` so that
    // instance swaps keep it; that bookkeeping is ignored and never written.
    if let Some(overrides) = object.get("overrides")
        && !overrides
            .as_array()
            .is_some_and(|items| items.iter().all(|item| item == "characters"))
    {
        return Err("text overrides other than characters are outside the profile".to_owned());
    }
    let family = object
        .get("fontFamily")
        .and_then(Value::as_str)
        .ok_or("font family is missing")?;
    let face = FontFaceName {
        family: family.to_owned(),
        style: Some(
            object
                .get("fontStyle")
                .and_then(Value::as_str)
                .ok_or("font style is missing")?
                .to_owned(),
        ),
        weight: None,
        slant: None,
        postscript_name: None,
        version: None,
    };
    let size = object
        .get("fontSize")
        .and_then(number_or_text)
        .filter(|size| *size > 0.0)
        .ok_or("font size is missing")?;
    // FigCraft centres the line box (half-leading) and rounds line pitches to
    // whole pixels.
    let mut style = TextStyle {
        line_height_snap: LineHeightSnap::WholePixel,
        leading: LeadingModel::HalfLeading,
        ..TextStyle::default()
    };
    let line_height = match object.get("lineHeight") {
        None => {
            style.line_height_rule = Some(LineHeightRule::FontMetrics);
            None
        }
        Some(Value::String(text)) if text.eq_ignore_ascii_case("auto") => {
            style.line_height_rule = Some(LineHeightRule::FontMetrics);
            None
        }
        Some(Value::String(text)) if text.ends_with('%') => {
            let value = percent(text)
                .filter(|value| *value > 0.0)
                .ok_or("line height is malformed")?;
            style.line_height_rule = Some(LineHeightRule::Percent(value));
            None
        }
        Some(value) => Some(
            number_or_text(value)
                .filter(|value| *value > 0.0)
                .ok_or("line height is malformed")?,
        ),
    };
    style.letter_spacing = match object.get("letterSpacing") {
        None => TextLength::default(),
        Some(Value::String(text)) if text.ends_with('%') => {
            let value = percent(text).ok_or("letter spacing is malformed")?;
            if value == 0.0 {
                TextLength::default()
            } else {
                TextLength::Percent(value)
            }
        }
        Some(value) => {
            let value = number_or_text(value).ok_or("letter spacing is malformed")?;
            TextLength::Px(if value == 0.0 { 0.0 } else { value })
        }
    };
    style.align = match object
        .get("textAlign")
        .and_then(Value::as_str)
        .unwrap_or("left")
    {
        "left" => TextAlign::Left,
        "center" => TextAlign::Center,
        "right" => TextAlign::Right,
        other => return Err(format!("text alignment {other} is outside the profile")),
    };
    match object
        .get("textAutoResize")
        .and_then(Value::as_str)
        .unwrap_or("widthAndHeight")
    {
        "widthAndHeight" => {}
        "height" => style.wrap = TextWrap::Word,
        "none" => {
            style.wrap = TextWrap::Word;
            style.overflow = TextOverflow::Visible;
        }
        other => return Err(format!("text auto-resize {other} is outside the profile")),
    }
    // `node.get` omits `fills` when a text has none: its glyphs are invisible.
    style.color = match fill(node)? {
        None => Some(transparent()),
        Some(color) if color == nuif_core::black() => None,
        Some(color) => Some(color),
    };
    let content = object
        .get("characters")
        .and_then(Value::as_str)
        .ok_or("characters are missing")?;
    Ok((
        TextContent {
            content: content.to_owned(),
            font: family.to_owned(),
            font_sha256: None,
            font_asset: Some(face_asset_id(&face)),
            size,
            line_height,
            style,
        },
        face,
    ))
}

const fn transparent() -> Color {
    Color {
        space: ColorSpace::Srgb,
        red: 0.0,
        green: 0.0,
        blue: 0.0,
        alpha: 0.0,
    }
}

/// `node.set` keys for a text entity, or why it has no `FigCraft` form.
fn text_params(
    document: &Document,
    entity: &Entity,
    params: &mut Map<String, Value>,
    pointer: &str,
) -> Result<(), AdapterError> {
    let unsupported = |what: &str| {
        AdapterError::UnsupportedDocument(format!("{pointer}: {what} in {NODES_PROFILE_NAME}"))
    };
    let text = entity
        .authored
        .text
        .as_ref()
        .ok_or_else(|| unsupported("a text without content has no FigCraft form"))?;
    let face = match text
        .font_asset
        .and_then(|asset| document.assets.get(&asset))
    {
        Some(Asset {
            kind: AssetKind::Font(FontAsset {
                face: Some(face), ..
            }),
            ..
        }) if text.font_sha256.is_none() => face,
        _ => return Err(unsupported("text must request a linked face")),
    };
    let style_name = face
        .style
        .as_deref()
        .ok_or_else(|| unsupported("a face without a style name has no FigCraft form"))?;
    let style = &text.style;
    if style.leading != LeadingModel::HalfLeading
        || style.line_height_snap != LineHeightSnap::WholePixel
    {
        return Err(unsupported(
            "text must use half-leading and whole-pixel line pitches",
        ));
    }
    if style.vertical_align != TextVerticalAlign::Top {
        return Err(unsupported(&format!(
            "vertical text alignment cannot be verified because node.get does not report {UNOBSERVED_TEXT_PROPERTIES}"
        )));
    }
    let line_height = match (text.line_height, style.line_height_rule) {
        (Some(value), None) => json!(value),
        (None, Some(LineHeightRule::Percent(value))) => json!(format!("{value}%")),
        (None, Some(LineHeightRule::FontMetrics)) => json!("auto"),
        _ => return Err(unsupported("an ambiguous line height has no FigCraft form")),
    };
    let letter_spacing = match style.letter_spacing {
        TextLength::Px(value) => json!(value),
        TextLength::Percent(value) => json!(format!("{value}%")),
    };
    let align = match style.align {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
        TextAlign::Start | TextAlign::End => {
            return Err(unsupported(
                "logical text alignment has no FigCraft form; use left, center or right",
            ));
        }
    };
    let auto_resize = match (style.wrap, style.overflow) {
        (TextWrap::None, TextOverflow::Clip) => "widthAndHeight",
        (TextWrap::Word, TextOverflow::Clip) => "height",
        (TextWrap::Word, TextOverflow::Visible) => "none",
        (TextWrap::None, TextOverflow::Visible) => {
            return Err(unsupported("unwrapped text with visible overflow"));
        }
    };
    let width_hugs = entity.authored.width == SizeIntent::Auto;
    let height_hugs = entity.authored.height == SizeIntent::Auto;
    let consistent = match auto_resize {
        "widthAndHeight" => width_hugs && height_hugs,
        "height" => !width_hugs && height_hugs,
        _ => !width_hugs && !height_hugs,
    };
    if !consistent {
        return Err(unsupported(
            "text sizing must match its wrap and overflow (auto-resize)",
        ));
    }
    let fills = match style.color {
        None => json!(["#000000"]),
        Some(color) if color == transparent() => json!([]),
        Some(color) => json!([color_hex(&color).ok_or_else(|| {
            AdapterError::UnrepresentableValue {
                pointer: format!("{pointer}/authored/text/style/color"),
            }
        })?]),
    };
    params.insert("characters".to_owned(), json!(text.content));
    params.insert("fontFamily".to_owned(), json!(face.family));
    params.insert("fontStyle".to_owned(), json!(style_name));
    params.insert("fontSize".to_owned(), json!(text.size));
    params.insert("lineHeight".to_owned(), line_height);
    params.insert("letterSpacing".to_owned(), letter_spacing);
    params.insert("textAlign".to_owned(), json!(align));
    params.insert("textAutoResize".to_owned(), json!(auto_resize));
    params.insert("fills".to_owned(), fills);
    Ok(())
}

fn face_asset(face: &FontFaceName) -> Asset {
    Asset {
        schema_version: 1,
        id: face_asset_id(face),
        name: Some(face.to_string()),
        resource: None,
        portability: AssetPortability::Linked,
        kind: AssetKind::Font(FontAsset {
            face_index: 0,
            decoder_profile: String::new(),
            names: Vec::new(),
            axes: std::collections::BTreeMap::new(),
            features: std::collections::BTreeMap::new(),
            coverage: Vec::new(),
            policy_evidence: std::collections::BTreeMap::new(),
            face: Some(face.clone()),
        }),
    }
}

fn corner_radius(node: &Value) -> Result<CornerRadii, String> {
    match node.get("cornerRadius") {
        None | Some(Value::Null) => Ok(CornerRadii::default()),
        Some(Value::Number(radius)) => radius
            .as_f64()
            .map(CornerRadii::uniform)
            .ok_or_else(|| "corner radius is malformed".to_owned()),
        Some(Value::Array(radii)) => {
            match radii.iter().map(Value::as_f64).collect::<Option<Vec<_>>>() {
                Some(values) if values.len() == 4 => Ok(CornerRadii {
                    top_left: values[0],
                    top_right: values[1],
                    bottom_right: values[2],
                    bottom_left: values[3],
                }),
                _ => Err("corner radii must be four numbers".to_owned()),
            }
        }
        Some(_) => Err("corner radius is malformed".to_owned()),
    }
}

fn stroke(node: &Value) -> Result<Option<Stroke>, String> {
    let strokes = node.get("strokes").and_then(Value::as_array);
    let Some(strokes) = strokes.filter(|strokes| !strokes.is_empty()) else {
        return Ok(None);
    };
    for key in [
        "strokeSides",
        "strokeTopWeight",
        "strokeRightWeight",
        "strokeBottomWeight",
        "strokeLeftWeight",
        "dashes",
        "widthProfile",
        "brush",
    ] {
        if node
            .get(key)
            .is_some_and(|value| !value.is_null() && value != &json!([]))
        {
            return Err(format!("{key} is outside RFC 0016"));
        }
    }
    let [paint] = strokes.as_slice() else {
        return Err("multiple strokes are outside RFC 0016".to_owned());
    };
    let object = paint.as_object().ok_or("stroke is not an object")?;
    if object.get("type").and_then(Value::as_str) != Some("solid")
        || object.keys().any(|key| key != "type" && key != "color")
    {
        return Err("only one plain solid stroke is in RFC 0016".to_owned());
    }
    let color = object
        .get("color")
        .and_then(Value::as_str)
        .and_then(hex_color)
        .ok_or("stroke colour is malformed")?;
    let width = node
        .get("strokeWeight")
        .and_then(Value::as_f64)
        .ok_or("stroke weight is missing")?;
    let align = match node.get("strokeAlign").and_then(Value::as_str) {
        Some("inside") => StrokeAlign::Inside,
        Some("center") => StrokeAlign::Center,
        Some("outside") => StrokeAlign::Outside,
        _ => return Err("stroke alignment is missing or unknown".to_owned()),
    };
    Ok(Some(Stroke {
        color,
        width,
        align,
    }))
}

fn fill(node: &Value) -> Result<Option<Color>, String> {
    let Some(fills) = node.get("fills").and_then(Value::as_array) else {
        return Ok(None);
    };
    match fills.as_slice() {
        [] => Ok(None),
        [paint] => {
            let object = paint.as_object().ok_or("fill is not an object")?;
            if object.get("type").and_then(Value::as_str) != Some("solid")
                || object.keys().any(|key| key != "type" && key != "color")
            {
                return Err("only one plain solid fill is in profile 0".to_owned());
            }
            object
                .get("color")
                .and_then(Value::as_str)
                .and_then(hex_color)
                .map(Some)
                .ok_or_else(|| "fill colour is malformed".to_owned())
        }
        _ => Err("multiple fills are outside profile 0".to_owned()),
    }
}

/// Imports a node snapshot as a profile-0 document.
///
/// # Errors
///
/// Rejects snapshots outside the bounded profile and documents that fail
/// validation.
#[expect(
    clippy::too_many_lines,
    reason = "identity repair and property mapping stay together so each fidelity outcome is auditable"
)]
pub fn import_nodes(
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
) -> Result<ImportedNodes, AdapterError> {
    let mut walked = Vec::new();
    for root in &snapshot.roots {
        walk(root, None, &mut walked)?;
    }
    let mut seen_hosts = BTreeSet::new();
    for item in &walked {
        if !seen_hosts.insert(item.id.clone()) {
            return Err(AdapterError::InvalidSnapshot(format!(
                "duplicate layer id {}",
                item.id
            )));
        }
    }

    // Identity: recorded correspondence, else pluginData, else derived. A
    // pluginData id held by several layers stays with the recorded or
    // lowest-numbered layer; the others are repaired.
    let claimed: BTreeMap<String, Option<EntityId>> = walked
        .iter()
        .map(|item| {
            let plugin = item
                .node
                .pointer(&format!("/pluginData/{}", NUIF_ID_KEY.replace('/', "~1")))
                .and_then(Value::as_str)
                .and_then(|text| text.parse::<EntityId>().ok());
            (item.id.clone(), plugin)
        })
        .collect();
    let numeric = |id: &str| id.parse::<u64>().unwrap_or(u64::MAX);
    let mut owner: BTreeMap<EntityId, String> = BTreeMap::new();
    for (host, entity) in &correspondence.nodes {
        if claimed.contains_key(host) {
            owner.insert(*entity, host.clone());
        }
    }
    let mut ordered: Vec<&Walked<'_>> = walked.iter().collect();
    ordered.sort_by_key(|item| numeric(&item.id));
    for item in &ordered {
        if let Some(Some(entity)) = claimed.get(&item.id) {
            owner.entry(*entity).or_insert_with(|| item.id.clone());
        }
    }
    let mut mapping = NodeCorrespondence {
        document: Some(correspondence.document.unwrap_or_else(|| {
            derived_id(
                "node-document",
                walked.first().map_or("figcraft", |item| item.id.as_str()),
            )
        })),
        nodes: BTreeMap::new(),
    };
    let mut repaired = Vec::new();
    let mut ids: BTreeMap<String, EntityId> = BTreeMap::new();
    for item in &walked {
        let plugin = claimed[&item.id];
        let entity = match plugin {
            Some(entity) if owner.get(&entity) == Some(&item.id) => entity,
            _ => {
                let entity = correspondence
                    .nodes
                    .get(&item.id)
                    .copied()
                    .filter(|entity| owner.get(entity).is_none_or(|holder| *holder == item.id))
                    .unwrap_or_else(|| derived_id("node", &item.id));
                repaired.push(item.id.clone());
                entity
            }
        };
        ids.insert(item.id.clone(), entity);
        mapping.nodes.insert(item.id.clone(), entity);
    }

    let Some(document_id) = mapping.document else {
        return Err(AdapterError::PlanMismatch);
    };
    let mut document = Document::empty(document_id);
    let mut fidelity = Vec::new();
    let mut correspondences = Vec::new();
    for item in &walked {
        let id = ids[&item.id];
        let node = item.node;
        let kind = node_type(node);
        let pointer = |property: &str| format!("/host/nodes/{}/{property}", item.id);
        let text = (kind == "TEXT").then(|| plain_text(node).ok()).flatten();
        let mapped = supported_type(kind) || text.is_some();
        let mut entity = if mapped {
            let entity_kind = match kind {
                "FRAME" => EntityKind::Container,
                "RECTANGLE" => EntityKind::Shape(ShapeKind::Rectangle),
                "TEXT" => EntityKind::Text,
                _ => EntityKind::Shape(ShapeKind::Ellipse),
            };
            Entity::new(id, entity_kind)
        } else {
            let bytes = serde_json::to_vec(&opaque_payload(node))
                .map_err(|error| AdapterError::InvalidSnapshot(error.to_string()))?;
            fidelity.push(FidelityEntry {
                target: CorrespondenceTarget::Entity { id },
                pointer: pointer("type"),
                status: Fidelity::PreservedUnrenderable {
                    namespace: OPAQUE_NAMESPACE.to_owned(),
                },
            });
            Entity::new(
                id,
                EntityKind::Unknown(UnknownKind {
                    namespace: OPAQUE_NAMESPACE.to_owned(),
                    kind: kind.to_ascii_lowercase(),
                    schema_version: 1,
                    payload: OpaquePayload {
                        encoding: OpaqueEncoding::Octets,
                        bytes,
                    },
                }),
            )
        };
        entity.name = node.get("name").and_then(Value::as_str).map(str::to_owned);
        if mapped {
            let width = sizing(node, "horizontal", "width");
            let height = sizing(node, "vertical", "height");
            match (width, height) {
                (Some(width), Some(height)) => {
                    entity.authored.width = width;
                    entity.authored.height = height;
                }
                _ => {
                    return Err(AdapterError::InvalidSnapshot(format!(
                        "layer {} has unknown sizing",
                        item.id
                    )));
                }
            }
            if !item.in_flow {
                if item.parent.is_some()
                    && node.get("absolute").and_then(Value::as_bool) == Some(true)
                {
                    fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id },
                        pointer: pointer("absolute"),
                        status: Fidelity::Unsupported {
                            reason: "absolute children of auto layout are outside profile 0"
                                .to_owned(),
                        },
                    });
                }
                entity.authored.position = Point {
                    x: number(node, "/x"),
                    y: number(node, "/y"),
                };
            }
            if kind == "FRAME" {
                let layout = &mut entity.authored.layout;
                match layout_mode(node) {
                    "vertical" => {
                        layout.family = LayoutFamily::Stack;
                        layout.direction = FlowDirection::Column;
                    }
                    "horizontal" => {
                        layout.family = LayoutFamily::Stack;
                        layout.direction = FlowDirection::Row;
                    }
                    _ => {}
                }
                if layout.family == LayoutFamily::Stack {
                    layout.gap = number(node, "/layout/gap");
                    layout.padding = Edges {
                        top: number(node, "/layout/padding/0"),
                        right: number(node, "/layout/padding/1"),
                        bottom: number(node, "/layout/padding/2"),
                        left: number(node, "/layout/padding/3"),
                    };
                    layout.align = match node.pointer("/layout/crossAlign").and_then(Value::as_str)
                    {
                        Some("center") => Align::Center,
                        Some("max") => Align::End,
                        _ => Align::Start,
                    };
                }
            }
            if kind != "TEXT" {
                match fill(node) {
                    Ok(color) => entity.authored.fill = color,
                    Err(reason) => fidelity.push(FidelityEntry {
                        target: CorrespondenceTarget::Entity { id },
                        pointer: pointer("fills"),
                        status: Fidelity::Unsupported { reason },
                    }),
                }
            }
            let visual = &mut entity.authored.visual;
            visual.visible = node.get("visible").and_then(Value::as_bool) != Some(false);
            if let Some(opacity) = node.get("opacity").and_then(Value::as_f64) {
                visual.opacity = opacity;
            }
            visual.clip_content = node.get("clip").and_then(Value::as_bool) == Some(true);
            match corner_radius(node) {
                Ok(radii) if radii.is_zero() || kind != "ELLIPSE" => visual.corner_radius = radii,
                Ok(_) => fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("cornerRadius"),
                    status: Fidelity::Unsupported {
                        reason: "corner radii on ellipses are outside RFC 0016".to_owned(),
                    },
                }),
                Err(reason) => fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("cornerRadius"),
                    status: Fidelity::Unsupported { reason },
                }),
            }
            match stroke(node) {
                Ok(value) => visual.stroke = value,
                Err(reason) => fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("strokes"),
                    status: Fidelity::Unsupported { reason },
                }),
            }
            if let Some((content, face)) = text {
                entity.authored.text = Some(content);
                let asset = face_asset(&face);
                document.assets.entry(asset.id).or_insert(asset);
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer("text"),
                    status: Fidelity::Approximated {
                        reason: format!(
                            "node.get does not report {UNOBSERVED_TEXT_PROPERTIES}; their defaults are assumed and plans never write them"
                        ),
                    },
                });
            }
            for (property, reason) in unsupported_properties(node) {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer(property),
                    status: Fidelity::Unsupported { reason },
                });
            }
            for property in ["name", "size", "position", "layout", "fills", "visual"] {
                fidelity.push(FidelityEntry {
                    target: CorrespondenceTarget::Entity { id },
                    pointer: pointer(property),
                    status: Fidelity::Lossless,
                });
            }
            entity.children = children(node)
                .iter()
                .map(|child| host_id(child).map(|child| ids[&child]))
                .collect::<Result<_, _>>()?;
        }
        correspondences.push(HostCorrespondenceRecord {
            target: CorrespondenceTarget::Entity { id },
            host_object_id: item.id.clone(),
            host_property: None,
        });
        if item.parent.is_none() {
            document.roots.push(id);
        }
        document.entities.insert(id, entity);
    }
    if document
        .entities
        .values()
        .any(|entity| matches!(entity.kind, EntityKind::Unknown(_)))
    {
        document
            .extension_declarations
            .used
            .insert(OPAQUE_NAMESPACE.to_owned());
    }
    document.normalize_schema_version();
    let errors: Vec<String> = validate(&document)
        .into_iter()
        .filter(|diagnostic| diagnostic.severity == Severity::Error)
        .map(|diagnostic| diagnostic.code)
        .collect();
    if !errors.is_empty() {
        return Err(AdapterError::InvalidDocument(errors.join(",")));
    }
    let mut report = host_report(&document, HostDirection::Import, fidelity, correspondences)?;
    NODES_PROFILE_NAME.clone_into(&mut report.profile);
    Ok(ImportedNodes {
        document,
        correspondence: mapping,
        repaired,
        report,
    })
}

fn size_params(
    entity: &Entity,
    params: &mut Map<String, Value>,
    pointer: &str,
) -> Result<(), AdapterError> {
    for (intent, axis, length) in [
        (&entity.authored.width, "sizingH", "width"),
        (&entity.authored.height, "sizingV", "height"),
    ] {
        match intent {
            SizeIntent::Fixed(value) => {
                params.insert(axis.to_owned(), json!("fixed"));
                params.insert(length.to_owned(), json!(value));
            }
            SizeIntent::Auto if entity.kind == EntityKind::Container => {
                params.insert(axis.to_owned(), json!("hug"));
            }
            // Text hugs through its auto-resize mode (text_params).
            SizeIntent::Auto if entity.kind == EntityKind::Text => {}
            SizeIntent::Fill => {
                params.insert(axis.to_owned(), json!("fill"));
            }
            _ => {
                return Err(AdapterError::UnsupportedDocument(format!(
                    "{pointer}: sizing {intent:?} has no FigCraft form for this layer"
                )));
            }
        }
    }
    Ok(())
}

fn layout_params(entity: &Entity, params: &mut Map<String, Value>) -> Result<(), AdapterError> {
    if entity.kind != EntityKind::Container {
        return Ok(());
    }
    let layout = &entity.authored.layout;
    match (layout.family, layout.direction) {
        (LayoutFamily::Freeform, _) => {
            params.insert("layout".to_owned(), Value::Null);
        }
        (LayoutFamily::Stack, direction) => {
            params.insert(
                "layout".to_owned(),
                json!(if direction == FlowDirection::Row {
                    "horizontal"
                } else {
                    "vertical"
                }),
            );
            params.insert("gap".to_owned(), json!(layout.gap));
            params.insert(
                "padding".to_owned(),
                json!([
                    layout.padding.top,
                    layout.padding.right,
                    layout.padding.bottom,
                    layout.padding.left
                ]),
            );
            let align = match layout.align {
                Align::Start => "min",
                Align::Center => "center",
                Align::End => "max",
                Align::Stretch => {
                    return Err(AdapterError::UnsupportedDocument(
                        "stretch alignment has no FigCraft auto layout form".to_owned(),
                    ));
                }
            };
            params.insert("crossAlign".to_owned(), json!(align));
        }
        (family, _) => {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{family:?} layout is outside {NODES_PROFILE_NAME}"
            )));
        }
    }
    Ok(())
}

fn entity_params(
    document: &Document,
    entity: &Entity,
    in_flow: bool,
    pointer: &str,
) -> Result<Map<String, Value>, AdapterError> {
    let mut params = Map::new();
    if let Some(name) = &entity.name {
        params.insert("name".to_owned(), json!(name));
    }
    size_params(entity, &mut params, pointer)?;
    layout_params(entity, &mut params)?;
    let is_text = entity.kind == EntityKind::Text;
    if is_text {
        if entity.authored.fill.is_some() {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{pointer}: a text box fill has no FigCraft form; glyph colour is the text style colour"
            )));
        }
        text_params(document, entity, &mut params, pointer)?;
    } else {
        let fills = match &entity.authored.fill {
            None => json!([]),
            Some(color) => {
                json!([
                    color_hex(color).ok_or_else(|| AdapterError::UnrepresentableValue {
                        pointer: format!("{pointer}/fill"),
                    })?
                ])
            }
        };
        params.insert("fills".to_owned(), fills);
    }
    let visual = &entity.authored.visual;
    if visual.rotation != 0.0 {
        return Err(AdapterError::UnsupportedDocument(format!(
            "{pointer}: rotation is not mapped by {NODES_PROFILE_NAME}"
        )));
    }
    params.insert("visible".to_owned(), json!(visual.visible));
    params.insert("opacity".to_owned(), json!(visual.opacity));
    let radii = visual.corner_radius;
    if is_text {
        if !radii.is_zero() || visual.stroke.is_some() {
            return Err(AdapterError::UnsupportedDocument(format!(
                "{pointer}: corner radii and strokes on text are outside {NODES_PROFILE_NAME}"
            )));
        }
    } else if !matches!(entity.kind, EntityKind::Shape(ShapeKind::Ellipse)) {
        params.insert(
            "cornerRadius".to_owned(),
            json!([
                radii.top_left,
                radii.top_right,
                radii.bottom_right,
                radii.bottom_left
            ]),
        );
    }
    match &visual.stroke {
        _ if is_text => {}
        None => {
            params.insert("strokes".to_owned(), json!([]));
        }
        Some(stroke) => {
            let color =
                color_hex(&stroke.color).ok_or_else(|| AdapterError::UnrepresentableValue {
                    pointer: format!("{pointer}/stroke"),
                })?;
            params.insert("strokes".to_owned(), json!([color]));
            params.insert("strokeWeight".to_owned(), json!(stroke.width));
            let align = match stroke.align {
                StrokeAlign::Inside => "inside",
                StrokeAlign::Center => "center",
                StrokeAlign::Outside => "outside",
            };
            params.insert("strokeAlign".to_owned(), json!(align));
        }
    }
    if entity.kind == EntityKind::Container {
        params.insert("clip".to_owned(), json!(visual.clip_content));
    } else if visual.clip_content {
        return Err(AdapterError::UnsupportedDocument(format!(
            "{pointer}: content clipping applies to frames in {NODES_PROFILE_NAME}"
        )));
    }
    if !in_flow {
        params.insert("x".to_owned(), json!(entity.authored.position.x));
        params.insert("y".to_owned(), json!(entity.authored.position.y));
    }
    Ok(params)
}

/// Plans `figcraft-cli run` steps that make the host layer tree equal
/// `document`, verified by re-importing a simulated snapshot.
///
/// # Errors
///
/// Rejects changes to opaque layers, kind changes, layers absent from the
/// document (unless `retain_unmanaged` or `allow_deletions`), values without a
/// `FigCraft` form, and any plan that does not re-import to `document`.
#[expect(
    clippy::too_many_lines,
    reason = "plan stages stay together so each refusal is auditable"
)]
pub fn plan_nodes(
    document: &Document,
    snapshot: &NodeSnapshot,
    correspondence: &NodeCorrespondence,
    options: &HostOptions,
) -> Result<NodePlan, AdapterError> {
    let current = import_nodes(snapshot, correspondence)?;
    let host_of: BTreeMap<EntityId, String> = current
        .correspondence
        .nodes
        .iter()
        .map(|(host, entity)| (*entity, host.clone()))
        .collect();
    let mut steps = Vec::new();
    let mut created = Vec::new();
    let mut planned = current.correspondence.clone();
    planned.document = Some(document.id);

    for host in &current.repaired {
        let entity = current.correspondence.nodes[host];
        if document.entities.contains_key(&entity) {
            steps.push(CommandStep {
                command: "node.set".to_owned(),
                params: json!({"ids": [host_ref(host)], "pluginData": {NUIF_ID_KEY: entity.to_string()}}),
                name: None,
            });
        }
    }
    let mut removed = Vec::new();
    for (entity, host) in &host_of {
        if document.entities.contains_key(entity) {
            continue;
        }
        if options.allow_deletions {
            removed.push(host_ref(host));
        } else if !options.retain_unmanaged {
            return Err(AdapterError::UnsupportedHostChange(format!(
                "layer {host} is not in the document"
            )));
        }
    }
    if !removed.is_empty() {
        steps.push(CommandStep {
            command: "edit.delete".to_owned(),
            params: json!({"ids": removed}),
            name: None,
        });
    }

    // Top-down: create, reparent and update; then fix child order.
    let mut references: BTreeMap<EntityId, Value> = host_of
        .iter()
        .map(|(entity, host)| (*entity, host_ref(host)))
        .collect();
    let mut queue: Vec<(EntityId, Option<EntityId>)> =
        document.roots.iter().map(|root| (*root, None)).collect();
    let mut visited = BTreeSet::new();
    while let Some((id, parent)) = queue.first().copied() {
        queue.remove(0);
        if !visited.insert(id) {
            continue;
        }
        let entity = document
            .entities
            .get(&id)
            .ok_or(AdapterError::PlanMismatch)?;
        let in_flow = parent.is_some_and(|parent| {
            document.entities[&parent].authored.layout.family == LayoutFamily::Stack
        });
        let pointer = format!("/entities/{id}");
        let parent_ref = parent.map(|parent| references[&parent].clone());
        if let Some(existing) = current.document.entities.get(&id) {
            let host = host_of[&id].clone();
            if std::mem::discriminant(&existing.kind) != std::mem::discriminant(&entity.kind)
                || matches!(existing.kind, EntityKind::Unknown(_)) && existing != entity
            {
                return Err(AdapterError::UnsupportedHostChange(format!(
                    "layer {host} changes kind or opaque content"
                )));
            }
            let existing_parent = current.document.parent_of(id);
            if existing_parent != parent {
                let mut params = json!({"ids": [host_ref(&host)]});
                if let Some(parent_ref) = &parent_ref {
                    params["parent"] = parent_ref.clone();
                } else {
                    return Err(AdapterError::UnsupportedHostChange(format!(
                        "moving layer {host} to the page is outside this profile"
                    )));
                }
                steps.push(CommandStep {
                    command: "node.reparent".to_owned(),
                    params,
                    name: None,
                });
            }
            if !matches!(entity.kind, EntityKind::Unknown(_)) {
                let wanted = entity_params(document, entity, in_flow, &pointer)?;
                let existing_in_flow = existing_parent.is_some_and(|parent| {
                    current.document.entities[&parent].authored.layout.family == LayoutFamily::Stack
                });
                let present = entity_params(
                    &current.document,
                    existing,
                    existing_in_flow && existing_parent == parent,
                    &pointer,
                )
                .unwrap_or_default();
                let mut changed = Map::new();
                for (key, value) in wanted {
                    if present.get(&key) != Some(&value) {
                        changed.insert(key, value);
                    }
                }
                if !changed.is_empty() {
                    changed.insert("ids".to_owned(), json!([host_ref(&host)]));
                    steps.push(CommandStep {
                        command: "node.set".to_owned(),
                        params: Value::Object(changed),
                        name: None,
                    });
                }
            }
        } else {
            let kind = match entity.kind {
                EntityKind::Container => "frame",
                EntityKind::Shape(ShapeKind::Rectangle) => "rectangle",
                EntityKind::Shape(ShapeKind::Ellipse) => "ellipse",
                EntityKind::Text => "text",
                _ => {
                    return Err(AdapterError::UnsupportedDocument(format!(
                        "{pointer}: only frames, rectangles, ellipses and text can be created"
                    )));
                }
            };
            let mut props = entity_params(document, entity, in_flow, &pointer)?;
            props.insert(
                "pluginData".to_owned(),
                json!({NUIF_ID_KEY: id.to_string()}),
            );
            let mut params = json!({"type": kind, "props": props});
            if let Some(parent_ref) = &parent_ref {
                params["parent"] = parent_ref.clone();
            }
            let name = format!("n{}", created.len());
            let placeholder = format!("{PLAN_NODE_PREFIX}{id}");
            created.push((steps.len(), placeholder.clone()));
            steps.push(CommandStep {
                command: "node.create".to_owned(),
                params,
                name: Some(name.clone()),
            });
            planned.nodes.insert(placeholder, id);
            references.insert(id, json!({"$ref": name}));
        }
        if !matches!(entity.kind, EntityKind::Unknown(_)) {
            queue.extend(entity.children.iter().map(|child| (*child, Some(id))));
        }
    }

    // Child order, against the order the steps above produce.
    let simulated = simulate(snapshot, &steps, &created)?;
    let ordering = import_nodes(&simulated, &planned)?;
    for (id, entity) in &document.entities {
        let Some(observed) = ordering.document.entities.get(id) else {
            continue;
        };
        if observed.children == entity.children {
            continue;
        }
        let mut order = observed.children.clone();
        for (index, child) in entity.children.iter().enumerate() {
            if order.get(index) == Some(child) {
                continue;
            }
            let reference = references
                .get(child)
                .cloned()
                .ok_or(AdapterError::PlanMismatch)?;
            steps.push(CommandStep {
                command: "node.reorder".to_owned(),
                params: json!({"id": reference, "index": index}),
                name: None,
            });
            order.retain(|candidate| candidate != child);
            order.insert(index.min(order.len()), *child);
        }
    }

    let simulated = simulate(snapshot, &steps, &created)?;
    let reimported = import_nodes(&simulated, &planned)?;
    let mut observed = reimported.document.clone();
    if options.retain_unmanaged {
        observed
            .entities
            .retain(|id, _| document.entities.contains_key(id));
        observed
            .roots
            .retain(|id| document.entities.contains_key(id));
    }
    if observed != *document {
        return Err(AdapterError::PlanMismatch);
    }
    let correspondences = planned
        .nodes
        .iter()
        .filter(|(_, entity)| document.entities.contains_key(entity))
        .map(|(host, entity)| HostCorrespondenceRecord {
            target: CorrespondenceTarget::Entity { id: *entity },
            host_object_id: host.clone(),
            host_property: None,
        })
        .collect();
    let mut report = host_report(document, HostDirection::Export, Vec::new(), correspondences)?;
    NODES_PROFILE_NAME.clone_into(&mut report.profile);
    Ok(NodePlan {
        steps,
        planned_correspondence: planned,
        created,
        report,
    })
}

fn host_ref(host: &str) -> Value {
    host.parse::<u64>()
        .map_or_else(|_| json!(host), |id| json!(id))
}

fn reference_id(value: &Value, names: &BTreeMap<String, String>) -> Option<String> {
    match value {
        Value::Number(number) => number.as_u64().map(|id| id.to_string()),
        Value::String(text) => Some(text.clone()),
        Value::Object(object) => object
            .get("$ref")
            .and_then(Value::as_str)
            .and_then(|name| names.get(name).cloned()),
        _ => None,
    }
}

fn find_path(nodes: &[Value], id: &str) -> Option<Vec<usize>> {
    for (index, node) in nodes.iter().enumerate() {
        if host_id(node).ok().as_deref() == Some(id) {
            return Some(vec![index]);
        }
        if let Some(mut path) = find_path(children(node), id) {
            path.insert(0, index);
            return Some(path);
        }
    }
    None
}

fn node_at<'a>(roots: &'a mut [Value], path: &[usize]) -> Option<&'a mut Value> {
    let (first, rest) = path.split_first()?;
    let mut node = roots.get_mut(*first)?;
    for index in rest {
        node = node.get_mut("children")?.as_array_mut()?.get_mut(*index)?;
    }
    Some(node)
}

fn detach(roots: &mut Vec<Value>, id: &str) -> Option<Value> {
    let path = find_path(roots, id)?;
    if let [index] = path[..] {
        return Some(roots.remove(index));
    }
    let (last, parent_path) = path.split_last()?;
    let parent = node_at(roots, parent_path)?;
    Some(parent.get_mut("children")?.as_array_mut()?.remove(*last))
}

fn apply_props(node: &mut Value, params: &Map<String, Value>) {
    let Some(object) = node.as_object_mut() else {
        return;
    };
    for (key, value) in params {
        match key.as_str() {
            "name" | "width" | "height" | "x" | "y" | "visible" | "opacity" | "cornerRadius"
            | "strokeWeight" | "strokeAlign" | "clip" | "characters" | "fontFamily"
            | "fontStyle" | "fontSize" | "lineHeight" | "letterSpacing" | "textAlign" => {
                object.insert(key.clone(), value.clone());
            }
            "textAutoResize" => {
                // FigCraft derives a text's sizing from its auto-resize mode.
                let mode = value.as_str().unwrap_or_default();
                object.insert(key.clone(), value.clone());
                let sizing = object.entry("sizing").or_insert_with(|| json!({}));
                for axis in ["horizontal", "vertical"] {
                    let hugs = match mode {
                        "widthAndHeight" => true,
                        "height" => axis == "vertical",
                        _ => false,
                    };
                    let current = sizing.get(axis).and_then(Value::as_str).unwrap_or("fixed");
                    if hugs {
                        sizing[axis] = json!("hug");
                    } else if current == "hug" {
                        sizing[axis] = json!("fixed");
                    }
                }
            }
            "strokes" => {
                let strokes: Vec<Value> = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|color| json!({"type": "solid", "color": color}))
                    .collect();
                object.insert("strokes".to_owned(), Value::Array(strokes));
            }
            "sizingH" | "sizingV" => {
                let axis = if key == "sizingH" {
                    "horizontal"
                } else {
                    "vertical"
                };
                let sizing = object.entry("sizing").or_insert_with(|| json!({}));
                sizing[axis] = value.clone();
            }
            "layout" => {
                let mode = value.as_str().unwrap_or("none");
                let layout = object.entry("layout").or_insert_with(|| {
                    json!({"mode": "none", "gap": 0.0, "padding": [0.0, 0.0, 0.0, 0.0], "crossAlign": "min", "mainAlign": "min", "wrap": false})
                });
                layout["mode"] = json!(mode);
            }
            "gap" | "padding" | "crossAlign" => {
                let layout = object
                    .entry("layout")
                    .or_insert_with(|| json!({"mode": "none"}));
                layout[key.as_str()] = value.clone();
            }
            "fills" => {
                let fills: Vec<Value> = value
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|color| json!({"type": "solid", "color": color}))
                    .collect();
                object.insert("fills".to_owned(), Value::Array(fills));
            }
            "pluginData" => {
                let data = object.entry("pluginData").or_insert_with(|| json!({}));
                if let (Some(data), Some(new)) = (data.as_object_mut(), value.as_object()) {
                    for (key, value) in new {
                        data.insert(key.clone(), value.clone());
                    }
                }
            }
            _ => {}
        }
    }
}

/// Applies node plan steps to a snapshot copy with `FigCraft`'s documented
/// semantics for the commands this profile emits.
#[expect(
    clippy::too_many_lines,
    reason = "one match arm per emitted host command keeps the simulated semantics auditable"
)]
fn simulate(
    snapshot: &NodeSnapshot,
    steps: &[CommandStep],
    created: &[(usize, String)],
) -> Result<NodeSnapshot, AdapterError> {
    let mut roots = snapshot.roots.clone();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let placeholders: BTreeMap<usize, &str> = created
        .iter()
        .map(|(step, id)| (*step, id.as_str()))
        .collect();
    let fail = |step: usize| {
        AdapterError::ResultMismatch(format!("node simulation failed at step {step}"))
    };
    for (index, step) in steps.iter().enumerate() {
        let params = step.params.as_object().ok_or_else(|| fail(index))?;
        let ids: Vec<String> = params
            .get("ids")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|id| reference_id(id, &names))
            .collect::<Option<_>>()
            .ok_or_else(|| fail(index))?;
        match step.command.as_str() {
            "node.set" => {
                for id in &ids {
                    let path = find_path(&roots, id).ok_or_else(|| fail(index))?;
                    let node = node_at(&mut roots, &path).ok_or_else(|| fail(index))?;
                    apply_props(node, params);
                }
            }
            "edit.delete" => {
                for id in &ids {
                    detach(&mut roots, id).ok_or_else(|| fail(index))?;
                }
            }
            "node.create" => {
                let placeholder =
                    (*placeholders.get(&index).ok_or_else(|| fail(index))?).to_owned();
                let kind = params
                    .get("type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| fail(index))?;
                let mut node = json!({"id": placeholder, "type": kind.to_ascii_uppercase(), "sizing": {"horizontal": "fixed", "vertical": "fixed"}, "fills": []});
                if kind == "frame" {
                    node["children"] = json!([]);
                }
                if let Some(props) = params.get("props").and_then(Value::as_object) {
                    apply_props(&mut node, props);
                }
                match params.get("parent") {
                    Some(parent) => {
                        let parent = reference_id(parent, &names).ok_or_else(|| fail(index))?;
                        let path = find_path(&roots, &parent).ok_or_else(|| fail(index))?;
                        let parent = node_at(&mut roots, &path).ok_or_else(|| fail(index))?;
                        parent
                            .get_mut("children")
                            .and_then(Value::as_array_mut)
                            .ok_or_else(|| fail(index))?
                            .push(node);
                    }
                    None => roots.push(node),
                }
                if let Some(name) = &step.name {
                    names.insert(name.clone(), placeholder);
                }
            }
            "node.reparent" => {
                let parent = params
                    .get("parent")
                    .and_then(|parent| reference_id(parent, &names))
                    .ok_or_else(|| fail(index))?;
                for id in &ids {
                    let node = detach(&mut roots, id).ok_or_else(|| fail(index))?;
                    let path = find_path(&roots, &parent).ok_or_else(|| fail(index))?;
                    node_at(&mut roots, &path)
                        .and_then(|parent| parent.get_mut("children"))
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| fail(index))?
                        .push(node);
                }
            }
            "node.reorder" => {
                let id = params
                    .get("id")
                    .and_then(|id| reference_id(id, &names))
                    .ok_or_else(|| fail(index))?;
                let target = params
                    .get("index")
                    .and_then(Value::as_u64)
                    .and_then(|index| usize::try_from(index).ok())
                    .ok_or_else(|| fail(index))?;
                let path = find_path(&roots, &id).ok_or_else(|| fail(index))?;
                let (last, parent_path) = path.split_last().ok_or_else(|| fail(index))?;
                let siblings = if parent_path.is_empty() {
                    &mut roots
                } else {
                    node_at(&mut roots, parent_path)
                        .and_then(|parent| parent.get_mut("children"))
                        .and_then(Value::as_array_mut)
                        .ok_or_else(|| fail(index))?
                };
                let node = siblings.remove(*last);
                let target = target.min(siblings.len());
                siblings.insert(target, node);
            }
            _ => return Err(fail(index)),
        }
    }
    Ok(NodeSnapshot { roots })
}

/// Applies a node plan to a snapshot copy, as a dry run.
///
/// # Errors
///
/// Rejects steps outside the commands this profile emits.
pub fn simulate_node_plan(
    snapshot: &NodeSnapshot,
    plan: &NodePlan,
) -> Result<NodeSnapshot, AdapterError> {
    simulate(snapshot, &plan.steps, &plan.created)
}

/// Replaces placeholder ids with the layer ids returned by the applied steps.
///
/// # Errors
///
/// Rejects a result list that does not match the plan.
pub fn bind_node_results(
    plan: &NodePlan,
    results: &[Option<String>],
) -> Result<NodeCorrespondence, AdapterError> {
    if results.len() != plan.steps.len() {
        return Err(AdapterError::ResultMismatch(format!(
            "{} results for {} steps",
            results.len(),
            plan.steps.len()
        )));
    }
    let mut bound = plan.planned_correspondence.clone();
    for (step, placeholder) in &plan.created {
        let host = results[*step]
            .clone()
            .ok_or_else(|| AdapterError::ResultMismatch(format!("step {step} returned no id")))?;
        let entity = bound
            .nodes
            .remove(placeholder)
            .ok_or_else(|| AdapterError::ResultMismatch(format!("{placeholder} is not planned")))?;
        bound.nodes.insert(host, entity);
    }
    Ok(bound)
}
