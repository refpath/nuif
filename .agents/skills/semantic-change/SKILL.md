---
name: semantic-change
description: "Implement or review NUIF model, codec, semantic operations, session API or editor gestures that change authored state, including scoped security audits of input bounds, resource identity and replay. Exclude prose-only work and format-only mappings."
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


## Scoped security assessment

For a security audit, follow malformed documents and resource selectors through
codec, operation/session admission, atomic patch and replay. Keep resource
identity distinct from host path authority. Record revision/working-tree scope,
checked public bindings and unavailable editor or platform evidence.

Establish each claim against the strongest current control and owning contract.
Confirmed findings need a complete reachable boundary trace and evidence for
the stated consequence. Keep decisive unobserved facts as `needs_validation`,
with the exact missing check and no severity; reject disproved claims.
Distinguish source inspection, inspected tests, executed local tests and live
evidence. Group duplicate root causes and recheck previous findings against
current source and conditions.

Use the existing validation owner for authorized dummy-data regressions.
Executing untrusted code or hostile native/availability checks requires verified
OS isolation, no external networking, a sanitized environment and resource/time
limits. If unavailable, leave that execution unverified and continue source
review. A review grants no live/provider operations or agent-permission changes.
Independent verification is conditional on authorized, available delegation;
otherwise state the single-reviewer limit. Return findings in chat unless the
requested deliverable and repository contract permit a report.

Audit-method background: [Cloudflare's source-first workflow](https://github.com/cloudflare/security-audit-skill/tree/c1c8a8c1471069fb0e188eeaff69b8e8db6564a8/skills/security-audit).
