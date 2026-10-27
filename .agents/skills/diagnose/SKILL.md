---
name: diagnose
description: "Diagnose observed NUIF conformance, codec, patch/replay, adapter, editor or SDK failures. Retain the seed and minimized input/context and isolate the owning layer before patching; skip feature proposals without a failure."
---

# Diagnose a conformance divergence

Capture the failing command/assertion, source/canonical hash, profile/capability,
evaluation context, seed/operation sequence and tool/source revisions. Preserve
expected-value provenance: source standard, independent oracle, retained golden
or an in-repository comparison support different conclusions.

Reduce the fixture without losing the unknown payload, stale revision, resource
limit or ordering/race that triggers it. Start with
[nuif-testing](../../../crates/nuif-testing/src/lib.rs),
[shared assertions](../../../conformance/src/lib.rs) or the affected
[xtask gate](../../../xtask/src/main.rs). Retain a generated seed and shrunk
sequence so a resumed investigation can repeat the exact failure.

Test one causal hypothesis at a time across decoding/canonicalization, atomic
operation application, context evaluation, shaping/rendering, adapter fidelity,
SDK binding and GUI wiring. For editor defects,
[headless QA](../../../apps/editor/QA.md) is the semantic surface; shell automation
proves focus/pointer/keyboard wiring. A pixel match cannot prove unknown-data
preservation, and a successful parse cannot prove a lossless edit cycle.

Fix the earliest violated owner. Do not reorder bytes after hashing, suppress
fidelity loss or alter a golden to match unexplained output. When a hypothesis
fails, remove only the exploratory edits it motivated; retain unrelated work,
independently useful diagnostics and the rejected evidence. Reopen the model,
profile or oracle assumption when repeated patches fail to explain the result.

Retain a minimized regression with independent expected behavior, then rerun
the original failure and affected public surfaces. A dependency/browser/compiler
startup failure is not a behavioral red case. Report unavailable lanes and
select additional checks with [conformance-proof](../conformance-proof/SKILL.md);
never run the full install/research loop merely to diagnose guidance.
