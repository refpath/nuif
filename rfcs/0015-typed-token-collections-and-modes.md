---
id: nuif:rfc:0015
kind: rfc
status: proposed
---

# RFC 0015 — Typed token collections and modes

Status: proposed research contract for profile `nuif-tokens-modes-0`. The
model, validation, resolution and operations are implemented in `nuif-core`
and `nuif-protocol`; adapters for CSS custom properties and FigCraft variables
are separate profiles. No published conformance profile is claimed.

## Motivation

Profile 0 tokens are flat `{id, name, value}` records. Real token sources carry
more: CSS custom properties with class-scoped modes and `var()` aliases, DTCG
groups with typed values and aliases, Penpot token sets and themes, and
FigCraft or Figma variable collections with ordered modes, aliases and
per-mode values. Without a neutral representation, every adapter either drops
modes or stores them as vendor extensions, and no consumer can resolve a token
for a given mode.

## Prior art

| Source | Grouping | Modes | Alias | Value types |
|---|---|---|---|---|
| CSS custom properties | selector scope | selector or class context | `var(--x)` | untyped text |
| DTCG format | groups | none in the format; themes in tools | `{group.token}` | typed (`color`, `dimension`, …) |
| Penpot tokens | sets | themes activate sets | references | typed |
| FigCraft / Figma variables | collections | ordered modes per collection | variable alias | colour, number, string, boolean |

The common core is a typed token, a collection that owns an ordered mode list,
a value per mode with fallback to a default, and aliases. Selector-scoped
activation and theme-to-set mapping are adapter concerns.

## Proposed semantics

- **Collection.** `TokenCollection {id, name, modes, default_mode, tokens}`.
  `modes` is a non-empty ordered list of `{id, name}`; mode names are unique
  within the collection; `default_mode` is one of the modes. Collection and
  mode ids are stable `EntityId`s that must not collide with entity, token,
  collection, mode or document ids.
- **Membership and type.** `tokens` maps a member token id to
  `{token_type, mode_values}`. A token belongs to at most one collection. Its
  `Token.value` is its default-mode value, so a consumer unaware of collections
  still reads a valid value. `mode_values` holds values for non-default modes;
  a missing mode value means the default-mode value applies in that mode.
  Flat tokens outside collections keep profile-0 semantics. A mode value
  equal to the default-mode value resolves like an absent one; adapters and
  comparisons use the collapsed form (`collapse_redundant_mode_values`).
- **Types.** `color` is `{space: "srgb", r, g, b, a}` with finite real
  components in `[0, 1]`; `dimension` is a finite real length in CSS pixels;
  `number` is a finite real; `string` and `boolean` are the corresponding
  property values. Real components keep host floating-point colours exact;
  8-bit hex sources convert as `byte / 255` and back by rounding.
- **Alias.** A value of `PropertyValue::Token(target)` is an alias. A typed
  target must have the same type; an untyped target must resolve to a literal
  of that type. Aliases resolve through the target's collection using the
  selected mode for that collection. A cycle in the union of all mode values
  and an alias chain longer than 32 hops are refused.
- **Mode selection.** `token_mode_selections` maps an entity to
  `collection → mode`. The effective mode for a collection at an entity is the
  nearest ancestor-or-self selection, else the collection default.
- **Operations.** `set_token_collection` (insert or replace a whole collection),
  `remove_token_collection` and `set_token_mode_selection` (set or clear one
  selection) have exact inverses and follow the existing atomic, stale-base
  and post-validation rules. Token values continue to use `set_token`.
- **Envelope.** Collections and selections are version-2 envelope features
  under RFC 0014.

## Limits

256 collections, 64 modes per collection, 32 alias hops and 8,192 mode
selections per document. Collection members count against the existing token
limit; mode values count against the property-value, string and depth limits.

## Compatibility and loss

Documents without collections are unchanged. Calculated host values such as
FigCraft `ColorAlpha` and `ColorMix`, variable scopes, per-platform code syntax
and CSS values outside the declared profile have no neutral representation in
this profile; adapters must retain them as namespaced extensions or source
spans and emit fidelity entries.

## Security

All new collections are bounded before validation work. Alias validation is
iterative with explicit depth tracking, so adversarial alias graphs cannot
recurse on the native stack.

## Conformance

`crates/nuif-protocol/tests/token_collections.rs` covers version transitions,
canonical text and CBOR round trips with retained extensions, effective mode
and alias resolution, stale-base refusal, atomic refusal of type mismatch,
default-mode values, alias cycles, missing members and invalid selections, and
the one-over mode limit.

## Alternatives rejected

- **A `Color` variant in `PropertyValue`.** Changes every exhaustive value match
  and the profile-0 value set for one token type.
- **8-bit hex colour strings.** Not exact for floating-point host colours.
- **Required value for every mode.** Contradicts CSS fallback to `:root` and
  forces adapters to invent explicit values the source does not contain.
- **Theme-to-set activation as in Penpot.** Expressible as an adapter mapping
  onto collections; adding it to the core would encode one tool's workflow.

## Unresolved questions

- Typography, shadow and gradient composite token types.
- Whether units other than CSS pixels (for example `rem` with a declared root
  size) belong in `dimension`.
- Binding typed entity properties (fill, padding, gap) directly to tokens.
