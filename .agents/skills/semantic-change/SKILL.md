---
name: semantic-change
description: "Implement or review NUIF model, codec, semantic operations, session API or editor gestures that change authored state. Trace identity, atomic patches, replay and public bindings; skip prose-only work and format-only mappings."
---

# Change authored semantics

Read the owning `spec/` contract and relevant governance/RFC/ADR before changing
semantics. Trace core model/codec through
[protocol operations](../../../crates/nuif-protocol/src/lib.rs), the
[session API](../../../crates/nuif-api/src/lib.rs) and affected CLI/editor/binding.
Core crates remain independent of editor and vendor adapters.

For each changed invariant, state stable authored identity, explicit evaluation
context, base revision, enforcing owner and accepted/refused outcome. Authored
values are not resolved boxes; resource digests are not locator paths; unknown
bytes preserved do not imply their semantics were understood or rendered.

Retain discriminating cases at the public semantic boundary:

- Atomic patch success, stale base hash and malformed/one-over limits; failure
  leaves no partial mutation or successful acknowledgement.
- Replay/inversion/undo as relevant, comparing independent expected document
  identity and canonical bytes rather than calling the same transformation to
  manufacture its expected result.
- Unrelated edit plus encode/decode cycle preserves unknown payload, extension
  and resource identity where supported. See
  [conformance assertions](../../../conformance/src/lib.rs).
- Required capabilities unavailable: inspection/no-op copy and changed semantic
  transaction/save have different permissions; keep the refusal atomic.

For an editor gesture, prove the headless semantic operation/history first.
Then use [editor architecture](../../../apps/editor/ARCHITECTURE.md) and
[QA](../../../apps/editor/QA.md) for shell focus, pointer/keyboard, AccessKit and
adaptive layout wiring. A UI gesture must not bypass operations or create history
for a declared no-op. Respect the draft UI scope; attractive output is not a
substitute for semantic preservation.

A regression must fail for the intended behavior, not tool/build startup.
Review it against a plausible broken implementation. Run the affected owner and
public binding proof using [conformance-proof](../conformance-proof/SKILL.md).
Align normative text and actual profile claims without promoting a declared
capability or a local GUI run to independent conformance.
