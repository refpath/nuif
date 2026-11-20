//! Bounded structural CSS scanner: rule blocks, comments, strings and
//! declarations. It does not interpret selectors beyond exact matching of
//! whitespace-normalized top-level selector text.

use crate::{AdapterError, MAX_BLOCK_DEPTH};
use nuif_adapter::SourceSpan;
use std::collections::BTreeMap;

pub(crate) struct Declaration {
    pub name: String,
    pub mode: usize,
    pub value: SourceSpan,
}

pub(crate) struct Scanned {
    pub declarations: Vec<Declaration>,
    pub rejected: Vec<(String, String)>,
}

pub(crate) fn normalize_selector(selector: &str) -> String {
    strip_comments(selector)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_comments(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("/*") {
        output.push_str(&rest[..start]);
        output.push(' ');
        rest = rest[start + 2..]
            .find("*/")
            .map_or("", |end| &rest[start + 2 + end + 2..]);
    }
    output.push_str(rest);
    output
}

fn syntax(offset: usize, reason: &str) -> AdapterError {
    AdapterError::Syntax {
        offset,
        reason: reason.to_owned(),
    }
}

pub(crate) fn scan(
    source: &str,
    scopes: &BTreeMap<String, usize>,
) -> Result<Scanned, AdapterError> {
    let bytes = source.as_bytes();
    let mut scanned = Scanned {
        declarations: Vec::new(),
        rejected: Vec::new(),
    };
    // One frame per open block: the mode index for a declared top-level scope.
    let mut stack: Vec<Option<usize>> = Vec::new();
    let mut segment_start = 0;
    let mut parens = 0_usize;
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                let end = source[index + 2..]
                    .find("*/")
                    .ok_or_else(|| syntax(index, "unterminated comment"))?;
                index += 2 + end + 2;
                continue;
            }
            quote @ (b'"' | b'\'') => {
                index = skip_string(bytes, index, quote)?;
                continue;
            }
            b'(' => parens += 1,
            b')' => {
                parens = parens
                    .checked_sub(1)
                    .ok_or_else(|| syntax(index, "unbalanced `)`"))?;
            }
            b'{' if parens == 0 => {
                if stack.len() >= MAX_BLOCK_DEPTH {
                    return Err(syntax(index, "block nesting exceeds the profile limit"));
                }
                let frame = if stack.is_empty() {
                    scopes
                        .get(&normalize_selector(&source[segment_start..index]))
                        .copied()
                } else {
                    None
                };
                stack.push(frame);
                segment_start = index + 1;
            }
            b'}' if parens == 0 => {
                declaration(source, segment_start, index, &stack, &mut scanned)?;
                stack.pop().ok_or_else(|| syntax(index, "unbalanced `}`"))?;
                segment_start = index + 1;
            }
            b';' if parens == 0 => {
                declaration(source, segment_start, index, &stack, &mut scanned)?;
                segment_start = index + 1;
            }
            _ => {}
        }
        index += 1;
    }
    if !stack.is_empty() || parens != 0 {
        return Err(syntax(source.len(), "unterminated block or parenthesis"));
    }
    Ok(scanned)
}

fn skip_string(bytes: &[u8], start: usize, quote: u8) -> Result<usize, AdapterError> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'\n' => return Err(syntax(index, "newline in string")),
            byte if byte == quote => return Ok(index + 1),
            _ => index += 1,
        }
    }
    Err(syntax(start, "unterminated string"))
}

fn declaration(
    source: &str,
    start: usize,
    end: usize,
    stack: &[Option<usize>],
    scanned: &mut Scanned,
) -> Result<(), AdapterError> {
    let text = &source[start..end];
    let mut leading = 0;
    loop {
        let rest = &text[leading..];
        let trimmed = rest.trim_start();
        leading += rest.len() - trimmed.len();
        if !trimmed.starts_with("/*") {
            break;
        }
        // Comments were checked for termination by the scanner.
        leading += trimmed.find("*/").map_or(trimmed.len(), |end| end + 2);
    }
    let body = &text[leading..];
    let Some(after_dashes) = body.strip_prefix("--") else {
        return Ok(());
    };
    let Some(colon) = after_dashes.find(':') else {
        return Err(syntax(start + leading, "custom property without `:`"));
    };
    let name = after_dashes[..colon].trim_end();
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        scanned.rejected.push((
            name.to_owned(),
            "custom property name is outside the ASCII identifier subset".to_owned(),
        ));
        return Ok(());
    }
    let value_start_in_body = 2 + colon + 1;
    let raw_value = &body[value_start_in_body..];
    let value_leading = raw_value.len() - raw_value.trim_start().len();
    let trimmed = raw_value.trim();
    let value_start = start + leading + value_start_in_body + value_leading;
    let span = SourceSpan {
        start: value_start,
        end: value_start + trimmed.len(),
    };
    match stack {
        [Some(mode)] => scanned.declarations.push(Declaration {
            name: name.to_owned(),
            mode: *mode,
            value: span,
        }),
        _ => scanned.rejected.push((
            name.to_owned(),
            "declared outside the declared top-level mode scopes".to_owned(),
        )),
    }
    Ok(())
}
