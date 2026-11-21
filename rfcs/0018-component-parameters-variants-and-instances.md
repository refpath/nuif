---
id: nuif:rfc:0018
kind: rfc
status: proposed
---

# RFC 0018 — Component parameters, variants and instances

Status: proposed research contract. The model, validation, envelope version,
operations, deterministic expansion, layout and render of materialized
instances and exporter refusals are implemented. No published conformance
profile is claimed.

## Motivation

Spec 03 describes components with typed parameters and instances with
parameter values and non-destructive overrides, and defines variants as
parameter configurations. Profile 0 has `Component` and `Instance` entity
kinds and a reference from instance to component, but no parameters,
overrides or materialization; render reports instances `unsupported`.
FigCraft and Figma model variants as sibling components in a set, Penpot as
components with variant properties, and React as props. A neutral contract
lets those hosts and code generators exchange design-system components
without vendor extensions.

## Proposed semantics

**Definition.** A `Component` entity may carry
`authored.component: ComponentDefinition`:

- `parameters`: ordered, uniquely named, typed: `boolean`, `text`, `enum`
  (one of `options`) and `component` (a component to instantiate, for
  instance swap). Each has a default.
- `variants`: configurations of every enum parameter other than all
  defaults, each with `overrides` applied to the one definition tree. The
  all-defaults configuration is the definition tree itself.

The component's children form its definition tree. A definition tree
contains no other `Component`.

**Bindings.** An entity in a definition tree may bind `visible` to a
boolean parameter, `text_content` to a text parameter, or (on a nested
instance) `component` to a component parameter of the nearest enclosing
component (`authored.bindings`).

**Overrides.** An override sets one property (`fill`, `visible`, `opacity`,
`rotation`, `corner_radius`, `stroke`, `clip_content`, `width`, `height`,
`layout`, whole `text`, a nested instance's `component` or one of its
`parameter` values, or a token `binding` (RFC 0019), applied after the
literal overrides of its list) of one
definition entity named by a path with one entity per component boundary:
empty for the root, `[d]` for a descendant `d`, `[n, d]` for a descendant
`d` of nested instance `n`'s component. An override list is ordered by
path, then property name, and addresses each property of a path once, so it
has one canonical encoding.

**Instance.** An `Instance` of a defined component may carry
`authored.instance`: parameter values that differ from the defaults and
overrides. Its appearance comes from its component: it authors no fill,
text, image, layout, visual properties, values or responsive overrides and
no children; its own position, width, height and grid placement place it.

**Expansion.** For evaluation, each instance of a defined component is
materialized: its root takes the component entity's properties, the
selected variant's root overrides, the instance's root overrides and the
instance's placement; each definition entity is copied with precedence,
lowest first, definition, selected variant's overrides, bindings,
instance's overrides, then overrides forwarded from enclosing instances.
Nested instances expand recursively and receive forwarded overrides with
the first path step removed; overrides and the visibility binding of a
nested instance itself become root overrides of its expansion. A
materialized entity's id is `nuif-materialize-id-0`: 128-bit FNV-1a over a
domain tag, the top-level instance id and the definition path, so layout
boxes and render commands for materialized content are stable. Instances in
a definition tree also expand in place, so a definition shown on the canvas
shows its nested instances. Instances of components without a definition
are unchanged.

**Envelope.** Any definition, binding or instance state needs envelope
version 5 (RFC 0014); each field is omitted when absent or empty.

**Operations.** `set_component_definition`, `set_bindings` and
`set_instance_state` replace one entity's field and return the previous
value as their inverse. A patch whose result is invalid is refused
atomically.

## Validation

`COMPONENT_DEFINITION_MISPLACED`, `COMPONENT_PARAMETER_INVALID`,
`COMPONENT_VARIANT_INVALID`, `COMPONENT_OVERRIDE_INVALID`,
`COMPONENT_BINDING_INVALID`, `COMPONENT_NESTED_DEFINITION`,
`COMPONENT_CYCLE` (through nested instances, component parameters and swap
overrides, bounded at 16 levels), `INSTANCE_STATE_MISPLACED`,
`INSTANCE_CHILDREN_AUTHORED`, `INSTANCE_APPEARANCE_AUTHORED`,
`INSTANCE_PARAMETER_INVALID` (unknown, mistyped, not an option or equal to
the default), `INSTANCE_VARIANT_MISSING`, `INSTANCE_OVERRIDE_INVALID` and
`INSTANCE_EXPANSION_FAILED`. Materialized entities are checked by the
visual and text validators and their errors are reported on the instance.
Bounds: 64 parameters, 256 enum options, 256 variants, 1,024 overrides per
list, 16 nesting levels and 65,536 materialized entities per expansion.

## Adapters

Exporters that do not map components refuse definitions, bindings and
instance state (`nuif_adapter::component_issues`). A host whose variants
are sibling components maps a set to one component with an enum parameter
per variant property when the variants' trees correspond one to one (same
structure and kinds); the first variant in the default configuration is
the definition tree and every other variant's differences become its
overrides. Sets whose variants differ in structure do not fit and are
reported.

## Compatibility and loss

Documents without these fields keep their bytes and evaluation. [RFC 0021](0021-structural-variants-and-slots.md) extends this representation
with alternate variant trees and slots. Exposed nested instance properties,
number and token parameters, overrides of names and interactions, and
component libraries across documents remain separate work.

## Security

Expansion is bounded in depth and size and rejects id collisions, so a
hostile document cannot make evaluation unbounded.

## Conformance

`crates/nuif-protocol/tests/components.rs` (version 5, strict round trip,
byte-exact inverse, expansion precedence with independently stated values,
nested forwarding, in-place expansion, layout of materialized subtrees and
every validation refusal), `crates/nuif-render/tests/instances.rs` (paint
with overrides; undefined components stay unsupported) and
`crates/nuif-cli/tests/components_refused.rs`.

## Alternatives rejected

- **Variants as separate definition trees.** Contradicts spec 03 and
  duplicates content that hosts edit together.
- **Materialized children stored in the document.** Derived data would
  drift from the definition and double every instance.
- **Instance appearance authored on the instance.** Two places for one
  value; root overrides express it once.
- **Overrides addressed by names or indices.** Names repeat and indices
  move; definition entity ids are stable.
