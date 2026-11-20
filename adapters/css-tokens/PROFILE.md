# `nuif-css-tokens-0` CSS custom-property token profile

Status: experimental executable profile in `crates/nuif-css-tokens`, checked by
`cargo xtask gate-css-tokens`. Directions: import and synchronize. It produces
RFC 0015 token collections in a version-2 document (RFC 0014).

## Declaration

A profile names one collection and an ordered list of scopes, each an exact
top-level selector and a mode name. The first scope's mode is the default
mode; several selectors may name the same mode. Selectors are compared after
comment removal and whitespace normalization; no selector matching or cascade
evaluation takes place.

## Mapping

| CSS | NUIF |
|---|---|
| `--name: …;` inside a declared scope | token `name` in the collection |
| value in a default-mode scope | `Token.value` |
| value in another mode's scope | collection `mode_values` entry |
| `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa` | `color`, components `byte / 255` |
| `rgb()` / `rgba()` with integer channels and a decimal or percent alpha | `color` |
| `<number>px` | `dimension` |
| plain decimal number | `number` |
| `var(--other)` without fallback | alias to token `other` |

Identities are SHA-256-derived from the profile name, collection name and the
token or mode name, so a re-import of the same names keeps the same ids. A
rename is a new token.

## Unsupported and retained

Every byte outside a mapped value span is retained. Each of the following
produces an `unsupported` fidelity entry and the token is not imported:
values outside the table (for example `oklch()`, `calc()`, `rem`, fallbacks),
declarations in undeclared scopes, at-rules or nested blocks, a token without
a default-mode value, a token declared twice for one mode, mode values of
different types, and aliases to unsupported or unmapped tokens. Alias cycles
are unsupported rather than errors.

## Synchronization

`synchronize` first re-imports the retained source and refuses it if it no
longer produces the retained document. Only values at existing
correspondences may change; each changed value replaces exactly its span with
canonical text (lower-case hex when every channel is a byte value, otherwise
`rgb(r g b / a)`; `Npx`; shortest decimal; `var(--name)`). Structural edits
(rename, new token, new mode value, removal) are refused as unmapped changes,
values without an exact representation are refused, and the output must
re-import to the edited document.

## Limits

1 MiB source, 4,096 tokens, 64 scopes and block nesting depth 64.

## Evidence

`crates/nuif-css-tokens/src/tests.rs`: import with independent expected
values, byte fixpoint for an unchanged document, single-span value edits,
alias and dimension edits, stale, unmapped and unrepresentable refusals,
ambiguous and cyclic declarations, oversized and malformed input and the
one-over token limit.
