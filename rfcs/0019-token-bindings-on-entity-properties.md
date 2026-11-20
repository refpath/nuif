---
id: nuif:rfc:0019
kind: rfc
status: proposed
---

# RFC 0019 — Token bindings on entity properties

Status: proposed research contract. The model, validation, envelope version,
operation, refresh with exact inverses, expansion and exporter refusals are
implemented. No published conformance profile is claimed.

## Motivation

RFC 0015 gives tokens collections, modes and aliases, but an entity can only
hold literal values. Design tools bind properties to variables (FigCraft and
Figma `boundVariables`, Penpot token application) and code binds them to
custom properties. A production design-system file bound fills, text
colours, gaps, padding, corner radii and strokes to variables on most layers
(`research/items/figcraft-interchange-and-adoption.md`). Without bindings an
importer must either drop the reference or keep the layer opaque.

## Proposed semantics

**Binding.** `authored.token_bindings` maps a bound property to a token:
`fill`, `text_color`, `stroke_color`, `stroke_width`, `corner_radius` (all
corners), `opacity`, `visible`, `gap`, `padding_top`/`right`/`bottom`/`left`,
`width`, `height` (fixed lengths), `font_size`, `line_height` (absolute),
`letter_spacing` (pixels) and `text_content`. Colour properties take colour
tokens, `visible` booleans, `text_content` strings, `opacity` numbers in
`[0, 1]`, and the others non-negative dimensions or numbers (letter spacing
may be negative).

**Authority.** The binding is authoritative. The property's literal is the
token's value resolved (through aliases) in the entity's effective modes:
for each collection, the nearest ancestor-or-self mode selection, else the
default mode. Colours convert to the nearest `f32` components. Keeping the
literal makes every consumer that reads literals correct and keeps canonical
documents self-contained.

**Refresh.** `Document::refresh_token_bindings` sets every bound literal.
Patch application refreshes after the last transaction and before
validation, and the inverse patch starts with operations that restore the
literals the refresh changed, so a token value change, a mode selection, a
binding or an unbinding each has a byte-exact undo. A literal written
directly onto a bound property is replaced by the refresh; unbind it to set
a literal.

**Components.** An override (RFC 0018) or a parameter binding of the same
property replaces a token binding on the materialized entity, and
materialized entities refresh in their own modes, so an instance under a
frame that selects a dark mode resolves its bound fills in that mode. A
`binding` override binds or unbinds one property of a definition entity, so
variants and instances can bind a property to another token; within one
override list, binding overrides apply after literal overrides, so the
result does not depend on the list's canonical order.

**Envelope.** Any binding needs envelope version 6 (RFC 0014); the field is
omitted when empty.

## Validation

`TOKEN_BINDING_MISSING` (unknown token or unresolvable alias),
`TOKEN_BINDING_TYPE_MISMATCH`, `TOKEN_BINDING_TARGET_INVALID` (a text
property without text, a stroke property without a stroke) and
`TOKEN_BINDING_STALE` (a literal that differs from its resolution).

## Adapters

Exporters that write literals only refuse bindings
(`nuif_adapter::token_binding_issues`) instead of exporting the resolved
value silently. Host adapters map variable bindings through their variable
correspondence.

## Compatibility and loss

Documents without bindings keep their bytes. Per-corner radii, per-side
strokes, effects, gradients and composite (typography) tokens are separate
work. Named styles, which group several properties, are not bindings.

## Conformance

`crates/nuif-protocol/tests/token_bindings.rs`: version 6; resolved literals
with independently stated values; byte-exact inverse of a patch that binds;
literals following a token value change and a mode selection with a
byte-exact undo; instance resolution in its own mode; overrides replacing
bindings; each validation refusal, including a stale document.
`crates/nuif-cli/tests/components_refused.rs` checks an exporter refusal.

## Alternatives rejected

- **Bindings only, no literal.** Every consumer would need token resolution
  and mode context to read any bound value.
- **Literal authoritative, binding as annotation.** A token change would not
  reach bound entities, and two values could disagree.
- **Validation without refresh.** Every token or mode change would have to
  list every affected literal.
