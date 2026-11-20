---
id: nuif:rfc:0016
kind: rfc
status: proposed
---

# RFC 0016 — Entity visual properties

Status: proposed research contract. The model, validation, envelope version,
operation, layout behaviour, exporter refusals and the FigCraft layer mapping
are implemented. Rendering is interim: hidden subtrees emit nothing, and every
other non-default visual property is reported `unsupported` at its pointer
while its subtree emits nothing, until the `nuif-render-visual-0` segment
lands. No published conformance profile is claimed.

## Motivation

Interface sources routinely hide layers, fade groups, round corners, outline
boxes and clip content. Profile 0 has none of these, so the FigCraft, Figma and
Penpot adapters report every such layer unsupported and exporters cannot tell
loss from absence. The draft scope of spec 05 already names opacity and
strokes; this RFC defines the smallest neutral set that the surveyed tools
share.

## Prior art

| Concept | CSS | SVG | Figma / FigCraft | Penpot |
|---|---|---|---|---|
| hidden | `display: none` (no box) | `display="none"` | `visible: false` (leaves auto layout) | `hidden` |
| opacity | group `opacity` | group `opacity` | layer opacity, applied to the group | `opacity` |
| rotation | `transform: rotate()` about the centre by default | `transform` | rotation about the layer origin | rotation about the centre |
| corner radius | `border-radius`, proportional clamp | `rx`/`ry` | per-corner radius, smoothing | per-corner radius |
| stroke | `border` (inside the box) / `outline` (outside) | centred `stroke` | weight, align inside / centre / outside | width, alignment |
| clip | `overflow: hidden` | `clipPath` | frame `clip` | `show-content` |

The shared core is visibility that removes layout participation, group
opacity, centre-pivot rotation that does not move layout boxes, four circular
corner radii with proportional clamping, one solid uniform stroke with an
explicit alignment, and clipping of descendants.

## Proposed semantics

`AuthoredProperties.visual` holds `VisualProperties`:

- `visible` (default `true`): `false` gives the entity and its subtree no
  layout box, no stack or grid slot, no gap, no paint and no accessibility
  node. Keeping the space while showing nothing is `opacity: 0`.
- `opacity` (default `1`, range `[0, 1]`): group opacity; the entity and its
  descendants composite as one layer.
- `rotation` (default `0`, degrees in `(-180, 180]`, clockwise-positive in
  y-down space): about the layout-box centre, applied after layout; layout
  boxes never move.
- `corner_radius` (default zeros): four circular radii in CSS corner order.
  When adjacent radii exceed a side, all radii scale by the same factor (CSS
  Backgrounds 3), `resolve_corner_radii`. Not valid on ellipses, paths or text.
- `stroke` (default none): one solid colour, a finite non-negative width and
  an alignment (`inside`, `center`, `outside`) with no default. A stroke never
  affects layout and paints above the entity's children. Not valid on text.
- `clip_content` (default `false`): descendants are clipped to the entity's
  shape (rounded and rotated); the entity's own stroke is not clipped.

**Paint order** (normative, new): for each root in `roots` order, recursively
skip a hidden subtree; push the world transform; begin an isolated group when
`opacity < 1`; paint the entity's fill, image and text; push the clip when
`clip_content`; paint children in `children` order; pop the clip; paint the
stroke; end the group. Later siblings paint above earlier ones.

**Operation.** `set_visual { entity, value }`, where `value` names one
property (`{"property": "opacity", "value": 0.5}`), with an exact inverse.
Collaboration keys are per property (`/authored/visual/opacity`, …), so
independent properties converge. Reconstruction proposals may not hide an
entity, or insert a hidden one, unless removal is allowed, because hiding
observed evidence is equivalent to removing it.

**Envelope.** Visual properties are an envelope version 3 feature under
RFC 0014. Every field is omitted at its default, so documents without visual
properties keep their bytes, and undoing the last visual change returns a
document to its earlier version byte-for-byte.

## Validation

`MODEL_NON_FINITE_NUMBER` for non-finite values, `VISUAL_OPACITY_OUT_OF_RANGE`,
`VISUAL_ROTATION_OUT_OF_RANGE`, `VISUAL_CORNER_RADIUS_NEGATIVE`,
`VISUAL_CORNER_RADIUS_KIND_INVALID`, `VISUAL_STROKE_WIDTH_NEGATIVE`,
`VISUAL_STROKE_COLOR_OUT_OF_RANGE` and `VISUAL_STROKE_KIND_INVALID`. The
structure has a fixed size and adds no resource limits.

## Obligations

- **Layout:** hidden entities are skipped in freeform, stack and grid layout,
  in gap counts and in grid placement; no other visual property is read.
- **Render:** until `nuif-render-visual-0` implements the paint order above
  with opacity groups, rounded and rotated geometry, strokes and clip masks
  under a bounded layer budget, every non-default visual property other than
  visibility is reported `unsupported` and its subtree emits nothing. Drawing
  it opaque or unrotated would be a forbidden substitution (spec 05).
- **Adapters:** every exporter that does not map a property refuses it with a
  property-level fidelity entry (`nuif_adapter::visual_issues`).

## Compatibility and loss

Version 1 and 2 documents are unchanged. Corner smoothing, per-side strokes,
dashes, caps and joins, multiple or gradient strokes, effects, blend modes,
masks, flips and skews are outside this RFC and stay unsupported or opaque.

## Security

No new input surface or unbounded structure. The future render segment must
bound live offscreen layers and clip masks with a typed resource error.

## Conformance

`crates/nuif-protocol/tests/visual_properties.rs` (each property's round
trip and byte-exact inverse, version transitions, every validation code with
atomic refusal, radius clamping), `crates/nuif-layout/tests/hidden_entities.rs`
(stack flow, gaps, grid cells, hidden roots, unchanged boxes for other
properties), `crates/nuif-render/tests/visual_interim.rs` (hidden subtrees,
reported and suppressed properties) and
`crates/nuif-cli/tests/visual_properties_refused.rs` (seven exporters × six
properties).

## Alternatives rejected

- **Flat fields beside `fill`.** Six checks at every refusal site and no
  single default test.
- **One whole-struct operation.** Independent controls would conflict in the
  collaboration register.
- **Origin-pivot rotation, or rotation that changes layout.** Not checkable
  against CSS layout oracles and specific to one tool.
- **A default stroke alignment.** It would privilege one tool's default.
- **Visibility that keeps the box.** Already expressible as `opacity: 0`; the
  surveyed tools remove hidden layers from auto layout.
