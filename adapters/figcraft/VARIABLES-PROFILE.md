# `nuif-figcraft-variables-0` FigCraft variables host profile

Status: experimental executable profile in `crates/nuif-figcraft`, checked by
`cargo xtask gate-figcraft`. Directions: import (snapshot to NUIF) and export
(NUIF to a command plan). Tested host: `figcraft-cli 0.18.1`. It maps FigCraft
variables onto RFC 0015 token collections and needs no FigCraft source change.

## Host surfaces

- Snapshot: the result object of the `variable.list` command, as returned by
  `figcraft-cli run` or the MCP server. `adapters/figcraft/fixtures/variables-list.json`
  is a synthetic snapshot captured from `figcraft-cli 0.18.1`.
- Plan: a JSON step list for `figcraft-cli run` or MCP `batch`, applied by the
  host as one all-or-nothing undo step. Steps use `variable.createCollection`,
  `variable.create`, `variable.set` and `variable.update`, with `as` / `$ref`
  for objects created in the same plan.

## Mapping

| FigCraft | NUIF |
|---|---|
| collection, ordered modes (index 0 default) | `TokenCollection`, ordered `TokenMode`s |
| `color` variable | `color` token |
| `number` variable whose scopes are non-empty and all dimensional (`CORNER_RADIUS`, `WIDTH_HEIGHT`, `GAP`, stroke, effect and text-size scopes) | `dimension` token |
| other `number` variable | `number` token |
| `string`, `boolean` variable | `string`, `boolean` token |
| `alias` value | alias (`PropertyValue::Token`) |
| value equal to the default-mode value | omitted mode value |

FigCraft stores colour components and numbers as `f32`. A stored component
that is the `f32` of `byte / 255` maps to exactly `byte / 255`; any other
stored value maps to the shortest decimal that round-trips its `f32`. Plans
send the real; a value whose `f32` does not map back to the same real is
refused as unrepresentable. Created `dimension` variables receive the scopes
`CORNER_RADIUS`, `WIDTH_HEIGHT` and `GAP`; created variables receive
`codeSyntax.WEB = var(--name)`.

## Identity

`VariablesCorrespondence` maps host collection, mode and variable ids to NUIF
ids and is persisted by the caller. Host objects without a correspondence get
SHA-256-derived ids. A plan assigns placeholder ids to created objects;
`bind_results` replaces them with the ids returned by the applied steps and the
post-apply snapshot.

## Unsupported and refused

Not imported, with an `unsupported` fidelity entry, and left untouched in the
host: `colorAlpha` and `colorMix` calculations, unknown value or variable
types, values that do not match the variable type, aliases to such variables.
Descriptions are reported unsupported and retained in the host. Plans refuse
documents with entities, mode selections or flat tokens, collection rename or
mode changes on existing host collections, deletions, type changes and
unrepresentable values. Every plan is applied to a simulated snapshot and
re-imported; it is returned only when the re-import equals the document.

## Limits

16 MiB snapshot, 256 collections, 64 modes per collection, 4,096 variables;
duplicate host ids and variables naming missing collections are refused.

## Evidence

- `crates/nuif-figcraft/src/tests.rs`: exact `f32` canonicalization; import of
  the captured CLI snapshot with independent expected values; CSS
  (`nuif-css-tokens-0`) to plan to simulated host to NUIF with canonical-hash
  equality; an empty plan for an unchanged document; a host edit that
  synchronizes to exactly one CSS span edit; refusals and hostile snapshots.
- `figcraft-variables-trial` (run by `gate-figcraft` when `NUIF_FIGCRAFT_CLI`
  is set) applies the plan with the real `figcraft-cli run`, re-reads
  `variable.list` and repeats the hash, no-op and host-edit checks. One local
  run with `figcraft-cli 0.18.1` on macOS passed on 2026-11-20. This is a
  single local native-host trial, not CI or independent evidence.
