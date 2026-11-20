//! Bounded structural CSS scanner: rule blocks, comments, strings and
//! declarations. It does not interpret selectors beyond exact matching of
//! whitespace-normalized top-level preludes.

use crate::{AdapterError, MAX_BLOCK_DEPTH};
use nuif_adapter::SourceSpan;
use std::collections::BTreeMap;

pub(crate) struct Declaration {
    pub name: String,
    /// Index of the declared scope whose block contains the declaration.
    pub scope: usize,
    pub value: SourceSpan,
}

/// A top-level block whose prelude matches a declared scope.
pub(crate) struct Block {
    pub scope: usize,
    /// Offset of the closing `}`.
    pub close: usize,
    /// Indentation of the block's first declaration, if any.
    pub indent: Option<String>,
    /// Whether the block is empty or its last declaration ends with `;`.
    pub terminated: bool,
}

pub(crate) struct Scanned {
    pub declarations: Vec<Declaration>,
    pub blocks: Vec<Block>,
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

struct Frame {
    scope: Option<usize>,
    indent: Option<String>,
    terminated: bool,
}

pub(crate) fn scan(
    source: &str,
    scopes: &BTreeMap<String, usize>,
) -> Result<Scanned, AdapterError> {
    let bytes = source.as_bytes();
    let mut scanned = Scanned {
        declarations: Vec::new(),
        blocks: Vec::new(),
        rejected: Vec::new(),
    };
    let mut stack: Vec<Frame> = Vec::new();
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
                let scope = if stack.is_empty() {
                    scopes
                        .get(&normalize_selector(&source[segment_start..index]))
                        .copied()
                } else {
                    None
                };
                stack.push(Frame {
                    scope,
                    indent: None,
                    terminated: true,
                });
                segment_start = index + 1;
            }
            b'}' if parens == 0 => {
                declaration(
                    source,
                    segment_start,
                    index,
                    false,
                    &mut stack,
                    &mut scanned,
                )?;
                let frame = stack.pop().ok_or_else(|| syntax(index, "unbalanced `}`"))?;
                if stack.is_empty()
                    && let Some(scope) = frame.scope
                {
                    scanned.blocks.push(Block {
                        scope,
                        close: index,
                        indent: frame.indent,
                        terminated: frame.terminated,
                    });
                }
                segment_start = index + 1;
            }
            b';' if parens == 0 => {
                declaration(source, segment_start, index, true, &mut stack, &mut scanned)?;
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
    terminated: bool,
    stack: &mut [Frame],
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
    if body.is_empty() {
        return Ok(());
    }
    if let Some(frame) = stack.last_mut() {
        frame.terminated = terminated;
        if frame.indent.is_none() {
            let prefix = &text[..leading];
            let line = prefix.rsplit('\n').next().unwrap_or("");
            if prefix.contains('\n') && line.bytes().all(|byte| byte == b' ' || byte == b'\t') {
                frame.indent = Some(line.to_owned());
            }
        }
    }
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
        [
            Frame {
                scope: Some(scope), ..
            },
        ] => scanned.declarations.push(Declaration {
            name: name.to_owned(),
            scope: *scope,
            value: span,
        }),
        _ => scanned.rejected.push((
            name.to_owned(),
            "declared outside the declared top-level scopes".to_owned(),
        )),
    }
    Ok(())
}
