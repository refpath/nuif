---
name: adapter-change
description: "Implement or review NUIF foreign-format import, export, synchronization or lowering, including scoped security audits of untrusted format/resource handling. Preserve identity, unknown data and exact-profile fidelity; exclude ordinary core operations and unsupported live-host claims."
---

# Change an interchange adapter

Read the changed format's profile and both directions of its parser/export/sync
path. The format-neutral
[adapter contracts](../../../crates/nuif-adapter/src/lib.rs) own correspondence
and fidelity reports; foreign object IDs/names do not replace NUIF authored identity.

Map the requested behavior through the adapter, session/CLI and retained-source
state. Use the actual profile rather than generalizing from successful parsing.
For example [HTML sync](../../../crates/nuif-html/src/sync.rs) and
[SVG sync](../../../crates/nuif-svg/src/sync.rs) have source-preservation obligations
that differ from flattening or a lossy export.

For each changed mapping, prove its supported direction and applicable failure:

- Independently expected identities/property correspondence and fidelity entry;
  loss, approximation, preserved-unrenderable and unsupported have distinct meanings.
- Unmapped source/unknown bytes survive an unrelated semantic edit and subsequent
  save. Round trip, no-op byte fixpoint and semantic equivalence are separate tests.
- Unsupported, ambiguous or stale foreign state fails before mutation when the
  owning profile requires refusal; a warning cannot silently authorize loss.
- Changed semantic values reach the intended foreign property without relocating
  unrelated source or granting arbitrary host/network/filesystem authority.

Use shared [conformance cases](../../../conformance/src/lib.rs) and the affected
format gate in [xtask](../../../xtask/src/main.rs). Expected output should come
from pinned source/standard fixtures or an independent implementation; report
where a differential oracle shares code with the implementation.

A compiled Figma/Canva shell and mock host fixture do not establish a live-host
round trip. Preserve the named API/profile/source revision and assigned host
identity in any real host evidence. A missing live environment leaves that tier
unverified while local preservation/refusal work can proceed. Select prerequisites
and side effects through [conformance-proof](../conformance-proof/SKILL.md).


## Scoped security assessment

For a security audit, name the exact foreign profile, direction, input bytes
and exposed host/resource boundary. Track file/font/parser limits, preserved
unknown content and emitted locators through their actual consumers. Keep
checked and deferred paths with the reviewed revision/working-tree scope.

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
