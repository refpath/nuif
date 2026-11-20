---
id: nuif:research:css-custom-properties
kind: standard
status: seed
title: CSS Custom Properties for Cascading Variables Level 1
source:
  url: https://www.w3.org/TR/css-variables-1/
  authors: [W3C CSS Working Group]
  published_at: "W3C Candidate Recommendation Snapshot, retrieved 2026-11-20"
  license: W3C Document License
retrieved_at: 2026-11-20
tags: [css, custom-properties, tokens, aliases, cascade, adapter]
confidence: 0.6
claims: [nuif:claim:sync-not-regenerate]
relations:
  - type: related_to
    target: nuif:research:dtcg
    note: CSS custom properties are untyped and scoped by the cascade, while DTCG tokens are typed and unscoped; both map onto RFC 0015 collections through declared adapter profiles.
  - type: related_to
    target: nuif:research:figcraft-interchange-and-adoption
    note: FigCraft variable codeSyntax.WEB values name the CSS custom property used by code.
links:
  spec: []
  adr: []
  rfc: [rfcs/0015-typed-token-collections-and-modes.md]
  code: [crates/nuif-css-tokens/src/lib.rs, adapters/css-tokens/PROFILE.md]
  experiments: [nuif:experiment:figcraft-variables-token-roundtrip]
---

# Summary

A custom property is a declaration whose name starts with `--`. Its value is a
token sequence kept unparsed until substitution, and `var(--name)` substitutes
the computed value of another custom property, with an optional fallback.
Values cascade and inherit like other properties, so the effective value
depends on the element and the selectors that match it.

## Evidence

Seed record. The definitions of custom properties, `var()` substitution,
guaranteed-invalid values for dependency cycles and inheritance have not yet
been checked against section locators of the cited snapshot.

## NUIF relevance

`nuif-css-tokens-0` interprets only declarations inside exact top-level
selectors that a profile maps to modes, and only a small typed value grammar.
Everything else in the stylesheet stays byte-exact and unmapped. Mapping a
selector to a mode is an adapter declaration, not a cascade evaluation.
