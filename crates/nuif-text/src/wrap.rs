use crate::{MAX_SHAPING_CODEPOINTS, ShapeRequest, ShapedRun, TextError, hard_lines};
use icu_segmenter::{LineSegmenter, options::LineBreakOptions};

/// Shapes wrapped text using Unicode line-break opportunities and the
/// original hard-line advances. Soft breaks discard trailing ASCII spaces
/// and tabs. Each resulting run is shaped again in its own line context.
///
/// # Errors
///
/// Propagates typed shaping failures and the complete text's codepoint limit.
pub fn shape_wrapped_lines(
    request: &ShapeRequest<'_>,
    width: f64,
    spacing: f64,
    shape: impl Fn(&ShapeRequest<'_>) -> Result<ShapedRun, TextError>,
) -> Result<Vec<ShapedRun>, TextError> {
    let codepoints = request.text.chars().count();
    if codepoints > MAX_SHAPING_CODEPOINTS {
        return Err(TextError::TooManyCodepoints {
            limit: MAX_SHAPING_CODEPOINTS,
            observed: codepoints,
        });
    }
    let mut result = Vec::new();
    let mut shape_line = |line: &str| {
        shape(&ShapeRequest {
            text: line,
            ..request.clone()
        })
    };
    for line in hard_lines(request.text) {
        let run = shape_line(line)?;
        let scale = run.font_size / f64::from(run.units_per_em);
        let offsets: Vec<_> = line.char_indices().map(|(index, _)| index).collect();
        let mut advances = vec![0.0; line.len() + 1];
        for glyph in &run.glyphs {
            if let Some(&index) = offsets.get(glyph.cluster as usize) {
                advances[index + 1] += f64::from(glyph.x_advance) * scale + spacing;
            }
        }
        accumulate(&mut advances);
        let lines = break_line(line, width, &advances);
        if lines.len() == 1 {
            result.push(run);
        } else {
            result.extend(
                lines
                    .into_iter()
                    .map(&mut shape_line)
                    .collect::<Result<Vec<_>, _>>()?,
            );
        }
    }
    Ok(result)
}

/// Counts wrapped lines using a constant advance per Unicode scalar.
#[must_use]
pub fn estimated_wrapped_line_count(text: &str, width: f64, advance: f64) -> usize {
    hard_lines(text)
        .into_iter()
        .map(|line| {
            let mut advances = vec![0.0; line.len() + 1];
            for (index, _) in line.char_indices() {
                advances[index + 1] = advance;
            }
            accumulate(&mut advances);
            break_line(line, width, &advances).len()
        })
        .sum()
}

fn accumulate(advances: &mut [f64]) {
    let mut total = 0.0;
    for advance in advances {
        total += *advance;
        *advance = total;
    }
}

fn break_line<'a>(line: &'a str, width: f64, advances: &[f64]) -> Vec<&'a str> {
    let mut output = Vec::new();
    let mut start = 0;
    let mut last = 0;
    let mut last_trimmed = 0;
    let segmenter = LineSegmenter::new_dictionary(LineBreakOptions::default());
    for next in segmenter.segment_str(line).skip(1) {
        let trimmed = line[..next].trim_end_matches([' ', '\t']).len();
        if last > start && advances[trimmed] - advances[start] > width {
            output.push(&line[start..last_trimmed.max(start)]);
            start = last;
        }
        last = next;
        last_trimmed = trimmed;
    }
    output.push(&line[start..]);
    output
}
