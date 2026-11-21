---
id: nuif:rfc:0021
kind: rfc
status: proposed
---

# RFC 0021 — Structural variants and component slots

FigCraft component sets can have different layer trees for different
configurations. A FigCraft slot frame can also display a component
instance in place of its definition children. Both require more than the
property overrides of [RFC 0018](0018-component-parameters-variants-and-instances.md).
This proposal adds alternate trees and named slots in envelope version 8.

## Alternate definitions

A variant can specify an `alternate_tree` containing the identifier of a
distinct, unbound container child of its owning component. The container
owns the variant's appearance and children. All configured alternate roots
are excluded from the default evaluation tree. The authored document
still contains them and their descendants.

The enum configuration selects the alternate root before materialization.
The instance keeps its own placement and identifier. Its selected
descendants keep identifiers derived from their selected definition
entities. IDs of layers from different trees remain distinct. An empty
override path addresses the materialized root. Other paths address the
chosen definition tree, with the existing path behavior across nested
instance boundaries. Configurations without an alternate root use the
default definition and the property overrides of RFC 0018.

## Slots

A `slot` parameter has an optional ordered list of preferred defined
components. A container in the definition binds its `slot` field to the
parameter. Every configuration tree binds each declared slot to one
container. A missing instance value leaves that container's authored
children in place.

A slot replacement is an ordered list of one to 64 distinct defined
components. Evaluation replaces the slot's children with default
instances of those components, sized from their definitions and placed
at the slot origin in freeform layout. The slot's own layout controls
their boxes in managed layouts. The replacement identity combines the
top-level instance, the slot definition path, and the inserted component
identifier. Reordering distinct components preserves their identities.
The instances use default configuration and parameter values.

Slot declarations, placeholder children and replacement lists remain
authored. Derived instances participate in the usual depth, cycle,
collision and materialized-entity limits. Parameter and binding errors
fail an entire patch. The existing component definition, bindings and
instance-state operations keep their inverse behavior. Older encodings
keep their bytes when the new fields are absent.

## FigCraft mapping and evidence

A fully observed set can use alternate tree mapping when a variant's
non-instance layer names, layer types, order or cardinality differ. The adapter retains
each mapped layer's correspondence. Edit plans support selecting the
configurations and creating their instances. Edits to the definitions of
structurally varied sets are refused. Switching a structural variant
requires a clear instance override list.

The adapter reads slot declarations from component properties and
the target name from the slot frame. It reads complete replacement
children from the instance's slot frame. Its writable subset supports
distinct default component instances and resets to definition content.
Slot declarations and target bindings are read-only in the adapter.
An incomplete snapshot or a slot containing arbitrary layers, repeated
components, or customized inserted instances stays opaque.

The [protocol test](../crates/nuif-protocol/tests/components.rs) asserts
selected entity identities, codec round trip, rejection of duplicate
slot components, and byte-exact inverse. The [native FigCraft trial](../crates/nuif-figcraft/src/bin/figcraft-variables-trial.rs)
exercises a structural variant with an additional rectangle and a slot
whose two inserted components are reread and reset.

Storing variant deltas as visibility overrides would conflate an absent
layer with a hidden layer. Storing complete replacement trees on every
instance would duplicate authored content and require new lifetime
rules. This proposal keeps configuration trees on the component and
uses references for bounded instance slot replacements.
