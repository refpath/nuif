---
id: nuif:rfc:0017
kind: rfc
status: proposed
---

# RFC 0017 — Linked fonts and text style

Status: proposed research contract. The model, validation, envelope version,
font binding, layout semantics, styled CPU previews and exporter refusals are
implemented.

## Motivation

Profile-0 text binds exact font bytes by SHA-256 and has an absolute line
pitch, one run and hard line breaks. FigCraft, Figma and CSS name fonts by
family and style and ship no font files, use relative line heights, letter
spacing, alignment and auto-resize. Their text layers therefore stay opaque.
Exact bytes remain the conformance baseline; this RFC adds a declared name
identity whose evaluation is honestly approximate until bytes are bound.

## Proposed semantics

**Identity.** `FontAsset.face` declares a face (`family`, optional `style`,
`weight`, `slant`, `postscript_name`, `version`). A text with no
`font_sha256` requests the face of its `font_asset`. One shared asset per face
gives one place to bind bytes later. Binding resolution distinguishes the
request (`Digest` or `Face`) from the asset state:

| Request | Asset | Binding |
|---|---|---|
| digest, no asset | — | `Unbound` (profile 0) |
| digest or face | exact bytes | `Exact` (a digest must match) |
| digest or face | substituted bytes | `Substituted` |
| digest or face | unavailable, no bytes | `Unavailable` |
| face | linked, no bytes | `LinkedFace` |
| no digest | no asset, or asset without a face | invalid |

Bytes are bound later with the existing `set_asset` operation, keeping the
`AssetId`; undo returns the text to `LinkedFace`. The core never resolves a
name to bytes; host resolution belongs to adapters and surfaces. A face-only
asset carries no decoder profile.

**Style.** `TextContent.line_height` becomes optional and `TextContent.style`
(`TextStyle`) is added. Exactly one of `line_height` and
`style.line_height_rule` (`percent` of size, or `font_metrics`) is present.
Further fields: `line_height_snap` (`whole_pixel` rounds pitches ≥ 1 px,
ties up), `leading` (`half_leading` or the profile-0 ascent-top), letter
spacing in px or percent of size (added after every glyph), horizontal and
vertical alignment, `wrap` (`none` or `word`) and `overflow`, and a glyph `color` (absent means opaque black; explicit black
is non-canonical).

**Evaluation.** Layout resolves line pitch by the rule and snap. Without face
metrics it uses `nuif-text-estimate-0`, with 0.6 em per character and 1.2 em
line metrics. For wrapped linked faces, layout uses the preview font's
advances to choose breaks and reports the substitution as `approximated`.
Render uses the text colour, half-leading, letter spacing, horizontal and
vertical alignment and the overflow rule. Missing preview glyphs are
reported at the font property.

`wrap: word` evaluates against the resolved box width. Within each hard
line, the evaluator selects the last fitting break opportunity using the
ICU4X 2.4 dictionary line segmenter and original shaped cluster advances.
A soft break removes trailing ASCII spaces and tabs. Runs are shaped again
in their new line context. Unbreakable segments can overflow and follow
the text overflow setting. Intrinsic height uses the wrapped line count.
Contextual reshaping can change the advances at a selected break.


**Envelope.** Any face-requested text, line-height rule, non-default style or
declared face needs envelope version 4 (RFC 0014). Every new field is omitted
at its default, so earlier documents keep their bytes.

## Validation

`TEXT_LINE_HEIGHT_AMBIGUOUS`, `TEXT_LINE_HEIGHT_RULE_INVALID`,
`TEXT_COLOR_OUT_OF_RANGE`, `TEXT_COLOR_NOT_CANONICAL`, non-finite letter
spacing as `MODEL_NON_FINITE_NUMBER`, and invalid identities as
`TEXT_FONT_BINDING_INVALID`. Layout adds `TEXT_FONT_LINKED`,
`TEXT_LINE_HEIGHT_ESTIMATED` and `TEXT_WRAP_NOT_EVALUATED` warnings.

## Adapters

Exporters pinned to exact-bytes text refuse RFC 0017 text. The FigCraft layer
profile maps plain single-style text with linked faces; rich runs, OpenType
features, variations, decorations, case, paragraph and list settings,
truncation and text direction keep a layer opaque.

## Compatibility and loss

Making `font_sha256` and `line_height` optional is allowed by the RFC 0014
amendment in spec 08: a later envelope version may make a field optional when
every earlier document keeps its encoding. Version 1–3 texts always carry
both. Rich text, features, variations, decorations, soft-wrap evaluation and
face-metric line heights are separate work.

## Preview font

The renderer embeds a static Noto Sans subset under the SIL Open Font
License 1.1. The input is the [pinned Google Fonts source](https://github.com/google/fonts/blob/ade3d1533e06b2b1462ffcde8e08b129627ca360/ofl/notosans/NotoSans%5Bwdth%2Cwght%5D.ttf)
whose SHA-256 is
`bfb7bb691513f12e734dc346c03a03f784912432d7e3fa8e56efcf906fe86b3d`.
The output SHA-256 is
`b0f37158d5c2493103be946645093b531c4a60dd1e0aa2aa822ff27312b087ec`.
The subset and its [license](../crates/nuif-text/assets/OFL-NotoSans.txt)
ship with the text shaper source. HarfBuzz 15.1.0 produced the subset with:

```sh
hb-subset NotoSans.ttf \
  --unicodes=20-24F,300-36F,370-52F,1E00-1EFF,2000-206F,20AC,2122,2190-2199,FFFD \
  --variations='wdth=100 wght=400' --output-file=NotoSans-preview.ttf
```

## Security

No platform font database is consulted by core evaluation; a host resolver
proposes an auditable `set_asset` transaction and must not record local
paths.

## Conformance

`crates/nuif-protocol/tests/linked_fonts.rs` (version 4, `LinkedFace`, strict
round trip, byte-exact inverse, line-height rules and snapping, every
validation refusal), `crates/nuif-render/tests/linked_text.rs` (estimated
layout, diagnostics, linked-face preview glyphs, styled raster
positioning and colour in the draw command) and `crates/nuif-cli/tests/text_style_refused.rs` (eight exporters).

## Alternatives rejected

- **The face on each text.** Many texts would repeat it and later binding
  would touch every text.
- **An empty digest as "no digest".** A sentinel value in a canonical schema.
- **Querying installed fonts.** Non-deterministic and a privacy leak.
- **Drawing a box for missing glyphs.** A forbidden substitution.
- **Text colour in the entity fill.** The fill paints the text box.
