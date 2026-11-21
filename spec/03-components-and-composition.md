---
id: nuif:spec:components-and-composition
kind: specification
status: draft
---

# 03 — Components and composition

Status: draft.

A `Component` is a reusable authored definition with typed parameters and named slots. An `Instance` references a component and carries parameter values and non-destructive overrides.

Core parameter classes: boolean, number, string/text, enum, token reference, asset reference and content/slot value.

Variants are named parameter configurations of a component.

Proposed RFC 0018 makes this executable at envelope version 5: boolean,
text, enum and component parameters; variants as enum configurations whose
overrides apply to one definition tree; bindings from definition entities
to parameters; instance parameter values and overrides addressed by
definition paths; and a deterministic, bounded expansion that evaluation
uses to lay out and paint instances.

[RFC 0021](../rfcs/0021-structural-variants-and-slots.md) adds two
envelope version 8 features. A variant may select a distinct authored
tree beneath the component. A slot binds a definition container to an
ordered instance replacement list of defined components. Evaluation
materializes the selected tree and slot contents with derived identities.

Composition supports references to external NUIF libraries and ordered override layers. Themes and brands SHOULD be expressed as token/layer opinions rather than destructive copies.

DTCG-compatible design tokens are the default token interchange representation. NUIF bindings add stable token identity and resolved context values.
