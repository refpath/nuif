---
id: nuif:rfc:0020
kind: rfc
status: proposed
---

# RFC 0020 — Stack arrangement and per-side strokes

FigCraft layers can wrap along either axis, distribute items within each
line, and assign four widths to a box stroke. The FigCraft layer adapter
previously needed an opaque layer for these properties. The proposed
fields extend stack layout and solid strokes in document envelope version 7.

## Stack arrangement

`LayoutStyle.stack` applies to `family: stack`. Its `main_align` field
defaults to `start` and also supports `center`, `end`, `space_between`,
`space_around` and `space_evenly`. Its optional `wrap` field specifies a
non-negative finite `cross_gap` and a `distribute_lines` flag that defaults
to false. Layout evaluates these properties after responsive direction and
gap overrides. Children retain their authored order and identity.

Line formation uses visible children in order. A wrapping stack starts
a new line before an item whose basis and preceding gap would exceed the
available inner main length, except that an empty line accepts one item of
any size. The main-axis basis of a fill item is zero. The maximum
cross-axis basis of the items in a line defines the line's cross size.
Cross-axis fill or stretch uses the resolved line cross size. A stack
without wrapping uses the available cross size for its single line.

Main-axis fill items equally divide positive remaining space in their line
after fixed gaps. Other lines use fixed gaps for start, center and end
alignment. Distributed alignment divides the surplus after the item widths
among only interior gaps (between), interiors plus half-size edges (around),
or interiors and equal-size edges (evenly). Between aligns a singleton at
the start. The wrapping decision uses the authored gap for all alignments.

Wrapped lines pack with the authored cross gap and cross alignment. When
`distribute_lines` is true, two or more lines divide positive surplus
cross space among their interior gaps. Items use the stack's cross alignment
within their respective lines. The existing intrinsic sizing rules apply.
Intrinsic sizing of a container from the measured sizes of its children and
baseline alignment remain open.

## Per-side strokes

A solid `Stroke` can specify `sides`, four non-negative finite widths
named `top`, `right`, `bottom` and `left`. When present, they supply
the paint widths on box geometry. The uniform `width` remains authored so
clearing `sides` restores that value. Alignment applies separately to
each side. Strokes never contribute to NUIF layout.

The CPU renderer draws the region between outer and inner box contours.
It offsets each edge according to the stroke alignment and adjusts each
adjacent corner radius by that edge's offset along the corresponding axis.
A collapsed inner box leaves a solid outer contour. Per-side widths apply
to boxes. Ellipses can use a uniform width, with concentric ellipse coverage
in the CPU preview.

## Encoding and operations

The default stack field and absent sides are omitted. Earlier documents
keep their canonical encodings. A non-default stack field or explicit
side widths require envelope version 7, including values stored in variant
or instance overrides. `set_layout` and `set_visual` retain their existing
transaction and inverse semantics. Validation rejects malformed values
before committing a transaction. Export profiles without a mapping report
the affected property and refuse an exact export.

## Evidence and limits

The native FigCraft CLI trial creates a padded wrapped row with two
lines and per-side rectangle strokes. It compares NUIF positions with
`node.get` boxes, edits the main-axis alignment, clears the first rectangle's
individual widths, then requires document equality and an empty second plan.
The protocol test exercises version 7 in both encodings, atomic rejection
and byte-exact inverse. Tests for CPU coverage use independently calculated
sample pixels. See [the native trial](../crates/nuif-figcraft/src/bin/figcraft-variables-trial.rs),
[the protocol tests](../crates/nuif-protocol/tests/visual_properties.rs)
and [the CPU tests](../crates/nuif-render/tests/visual.rs).

Wrap partitions the existing ordered child sequence in one pass. The fields
add no variable-size authored collections. Rendering uses the existing
target limit and a separate 128 MiB budget for live clip and opacity layers.

Representing wrapping as a grid would require new inferred track identities
whose positions depend on the viewport. Inferring a distributed stack from
absolute boxes would lose responsiveness. A color and alignment per side
would require a broader paint and mapping contract.
