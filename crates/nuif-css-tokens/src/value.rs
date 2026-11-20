//! Value syntax of `nuif-css-tokens-0` and its canonical CSS text.

use nuif_core::{Document, PropertyValue, TokenType, srgb_color_components, srgb_color_value};

/// Source unit of a dimension value.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unit {
    None,
    Px,
    Rem,
}

/// A parsed custom-property value inside the profile.
#[derive(Clone, Debug, PartialEq)]
pub enum CssValue {
    Literal {
        value: PropertyValue,
        token_type: TokenType,
        unit: Unit,
    },
    /// `var(--name)` or `var(--name, fallback)`.
    Alias {
        name: String,
        /// Byte range of the trimmed fallback within the raw value.
        fallback: Option<(usize, usize)>,
    },
}

/// Parses `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, integer-channel `rgb()` and
/// `rgba()`, `<number>px`, `<number>rem` (with a declared root size), plain
/// decimal numbers and `var(--name)` with an optional fallback. Returns `None`
/// for every other value.
#[must_use]
pub fn parse_css_value(raw: &str, root_font_size_px: Option<f64>) -> Option<CssValue> {
    if raw.trim() != raw {
        return None;
    }
    if let Some(inner) = raw
        .strip_prefix("var(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let (name_part, fallback) = match top_level_comma(inner) {
            Some(comma) => {
                let rest = &inner[comma + 1..];
                let leading = rest.len() - rest.trim_start().len();
                let trimmed = rest.trim();
                if trimmed.is_empty() {
                    return None;
                }
                let start = 4 + comma + 1 + leading;
                (&inner[..comma], Some((start, start + trimmed.len())))
            }
            None => (inner, None),
        };
        let name = name_part.trim().strip_prefix("--")?;
        let valid = !name.is_empty()
            && name
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        return valid.then(|| CssValue::Alias {
            name: name.to_owned(),
            fallback,
        });
    }
    parse_literal(raw, root_font_size_px)
}

/// Parses a literal (non-alias) value.
#[must_use]
pub fn parse_literal(raw: &str, root_font_size_px: Option<f64>) -> Option<CssValue> {
    let literal = |value, token_type, unit| CssValue::Literal {
        value,
        token_type,
        unit,
    };
    if let Some(hex) = raw.strip_prefix('#') {
        return parse_hex(hex).map(|value| literal(value, TokenType::Color, Unit::None));
    }
    if let Some(inner) = raw
        .strip_prefix("rgba(")
        .or_else(|| raw.strip_prefix("rgb("))
        .and_then(|rest| rest.strip_suffix(')'))
    {
        return parse_rgb(inner).map(|value| literal(value, TokenType::Color, Unit::None));
    }
    if let Some(number) = raw.strip_suffix("rem") {
        let root = root_font_size_px?;
        let value = parse_decimal(number)? * root;
        return value
            .is_finite()
            .then(|| literal(PropertyValue::Real(value), TokenType::Dimension, Unit::Rem));
    }
    if let Some(number) = raw.strip_suffix("px") {
        return parse_decimal(number)
            .map(|value| literal(PropertyValue::Real(value), TokenType::Dimension, Unit::Px));
    }
    parse_decimal(raw)
        .map(|value| literal(PropertyValue::Real(value), TokenType::Number, Unit::None))
}

fn top_level_comma(text: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (index, byte) in text.bytes().enumerate() {
        match byte {
            b'(' => depth += 1,
            b')' => depth = depth.checked_sub(1)?,
            b',' if depth == 0 => return Some(index),
            _ => {}
        }
    }
    None
}

fn parse_decimal(text: &str) -> Option<f64> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, ""));
    let valid = !(whole.is_empty() && fraction.is_empty())
        && whole.bytes().all(|byte| byte.is_ascii_digit())
        && fraction.bytes().all(|byte| byte.is_ascii_digit())
        && !(digits.contains('.') && fraction.is_empty());
    if !valid {
        return None;
    }
    text.parse::<f64>().ok().filter(|value| value.is_finite())
}

fn byte_component(value: u8) -> f64 {
    f64::from(value) / 255.0
}

fn parse_hex(hex: &str) -> Option<PropertyValue> {
    if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let nibble = |index: usize| u8::from_str_radix(&hex[index..=index], 16).ok();
    let pair = |index: usize| u8::from_str_radix(&hex[index..index + 2], 16).ok();
    let mut channels = [255_u8; 4];
    match hex.len() {
        3 | 4 => {
            for (index, channel) in channels.iter_mut().enumerate().take(hex.len()) {
                *channel = nibble(index)? * 17;
            }
        }
        6 | 8 => {
            for (index, channel) in channels.iter_mut().enumerate().take(hex.len() / 2) {
                *channel = pair(index * 2)?;
            }
        }
        _ => return None,
    }
    let [r, g, b, a] = channels;
    Some(srgb_color_value(
        byte_component(r),
        byte_component(g),
        byte_component(b),
        byte_component(a),
    ))
}

fn parse_channel(text: &str) -> Option<f64> {
    let text = text.trim();
    if text.is_empty() || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse::<u8>().ok().map(byte_component)
}

fn parse_alpha(text: &str) -> Option<f64> {
    let text = text.trim();
    let value = match text.strip_suffix('%') {
        Some(percent) => parse_decimal(percent)? / 100.0,
        None => parse_decimal(text)?,
    };
    (0.0..=1.0).contains(&value).then_some(value)
}

fn parse_rgb(inner: &str) -> Option<PropertyValue> {
    let (channels, alpha): (Vec<&str>, Option<&str>) = if inner.contains(',') {
        let parts: Vec<&str> = inner.split(',').collect();
        match parts.as_slice() {
            [r, g, b] => (vec![*r, *g, *b], None),
            [r, g, b, a] => (vec![*r, *g, *b], Some(*a)),
            _ => return None,
        }
    } else {
        let (left, alpha) = inner
            .split_once('/')
            .map_or((inner, None), |(left, alpha)| (left, Some(alpha)));
        (left.split_whitespace().collect(), alpha)
    };
    let [r, g, b] = channels.as_slice() else {
        return None;
    };
    let alpha = match alpha {
        Some(alpha) => parse_alpha(alpha)?,
        None => 1.0,
    };
    Some(srgb_color_value(
        parse_channel(r)?,
        parse_channel(g)?,
        parse_channel(b)?,
        alpha,
    ))
}

fn exact_byte(component: f64) -> Option<u8> {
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
    (byte_component(byte).to_bits() == component.to_bits()).then_some(byte)
}

/// Canonical CSS text for a literal value in `unit`, or `None` when the value
/// has no exact representation in the profile.
#[must_use]
pub fn literal_text(
    token_type: TokenType,
    unit: Unit,
    value: &PropertyValue,
    root_font_size_px: Option<f64>,
) -> Option<String> {
    match (token_type, value) {
        (TokenType::Dimension, PropertyValue::Real(number)) if number.is_finite() => match unit {
            Unit::Rem => {
                let root = root_font_size_px?;
                Some(format!("{}rem", number / root))
            }
            Unit::Px | Unit::None => Some(format!("{number}px")),
        },
        (TokenType::Number, PropertyValue::Real(number)) if number.is_finite() => {
            Some(format!("{number}"))
        }
        (TokenType::String, PropertyValue::String(text)) if is_raw_value(text) => {
            Some(text.clone())
        }
        (TokenType::Color, PropertyValue::Object(_)) => {
            let [r, g, b, a] = srgb_color_components(value)?;
            let (r, g, b) = (exact_byte(r)?, exact_byte(g)?, exact_byte(b)?);
            if a.to_bits() == 1.0_f64.to_bits() {
                Some(format!("#{r:02x}{g:02x}{b:02x}"))
            } else if let Some(alpha) = exact_byte(a) {
                Some(format!("#{r:02x}{g:02x}{b:02x}{alpha:02x}"))
            } else {
                Some(format!("rgb({r} {g} {b} / {a})"))
            }
        }
        _ => None,
    }
}

/// Canonical CSS text for any token value: a literal in `unit` or a
/// `var(--name)` alias with the optional retained fallback text.
#[must_use]
pub fn css_value_text(
    document: &Document,
    token_type: TokenType,
    unit: Unit,
    value: &PropertyValue,
    fallback: Option<&str>,
    root_font_size_px: Option<f64>,
) -> Option<String> {
    match value {
        PropertyValue::Token(target) => document.tokens.get(target).map(|token| {
            fallback.map_or_else(
                || format!("var(--{})", token.name),
                |fallback| format!("var(--{}, {fallback})", token.name),
            )
        }),
        literal => literal_text(token_type, unit, literal, root_font_size_px),
    }
}

/// Whether `text` can stand as a declaration value without changing the
/// surrounding CSS structure: non-empty, trimmed, one line, no comment
/// opener, no `;`, `{` or `}` outside strings, balanced parentheses and
/// closed strings.
#[must_use]
pub fn is_raw_value(text: &str) -> bool {
    if text.is_empty() || text.trim() != text || text.contains('\n') || text.contains("/*") {
        return false;
    }
    let mut depth = 0_usize;
    let mut quote = None;
    let mut escaped = false;
    for character in text.chars() {
        if let Some(open) = quote {
            if escaped {
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == open {
                quote = None;
            }
            continue;
        }
        match character {
            '"' | '\'' => quote = Some(character),
            '(' => depth += 1,
            ')' => match depth.checked_sub(1) {
                Some(next) => depth = next,
                None => return false,
            },
            ';' | '{' | '}' => return false,
            _ => {}
        }
    }
    quote.is_none() && depth == 0
}
