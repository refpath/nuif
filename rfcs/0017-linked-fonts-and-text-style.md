---
id: nuif:rfc:0017
kind: rfc
status: proposed
---

# RFC 0017 — Linked fonts and text style

Status: proposed research contract. The model, validation, envelope version,
font binding, layout semantics, text colour in render, exporter refusals and
interim render reporting are implemented. No published conformance profile is
claimed.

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
vertical alignment, `wrap` (`word` is stored; evaluation stays no-soft-wrap)
and `overflow`, and a glyph `color` (absent means opaque black; explicit black
is non-canonical).

**Evaluation.** Layout resolves line pitch by the rule and snap. Without face
metrics it uses `nuif-text-estimate-0`: 0.6 em per character and 1.2 em line
metrics. `LinkedFace`, font-metrics line heights and word wrapping are
reported `approximated`. Render uses the text colour. Until the renderer
implements half-leading, letter spacing, alignment other than start/left,
vertical alignment and visible overflow, each is reported `unsupported` and
the text emits nothing; `LinkedFace` emits nothing and is reported
`unsupported` because there are no glyphs.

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

## Security

No platform font database is consulted by core evaluation; a host resolver
proposes an auditable `set_asset` transaction and must not record local
paths.

## Conformance

`crates/nuif-protocol/tests/linked_fonts.rs` (version 4, `LinkedFace`, strict
round trip, byte-exact inverse, line-height rules and snapping, every
validation refusal), `crates/nuif-render/tests/linked_text.rs` (estimated
layout, diagnostics, no glyphs for a name-only face, colour in the draw
command) and `crates/nuif-cli/tests/text_style_refused.rs` (eight exporters).

## Alternatives rejected

- **The face on each text.** Many texts would repeat it and later binding
  would touch every text.
- **An empty digest as "no digest".** A sentinel value in a canonical schema.
- **Querying installed fonts.** Non-deterministic and a privacy leak.
- **Drawing a box for missing glyphs.** A forbidden substitution.
- **Text colour in the entity fill.** The fill paints the text box.
