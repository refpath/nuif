---
id: nuif:rfc:0014
kind: rfc
status: proposed
---

# RFC 0014 — Schema evolution and minimum envelope version

Status: proposed research contract. The minimum-version rule, the separate
entity and envelope version checks and the version-2 envelope are implemented
in `nuif-core` and exercised at the patch boundary by
`crates/nuif-protocol/tests/token_collections.rs`. No published conformance
profile is claimed.

## Motivation

Every model RFC that adds a field needs a compatibility rule. At revision
`af36b8c` the draft specifications disagreed: spec 07 loaded an entity with a
newer schema version as `Unknown`, while spec 08 made reading any newer record
an error. The core already implemented both rules for different record kinds
(an entity with a newer version must be represented as `Unknown`; a newer
document envelope is refused), but no text stated the split. The core also
decoded with `deny_unknown_fields` and had no rule for when a writer must
increase the envelope version. Raising the version for every document would
change the canonical bytes and hashes of every existing fixture without any
semantic change.

## Proposed semantics

1. **Record kinds.** An entity record with a schema version newer than the
   implementation supports loads as `Unknown` with namespace, kind, version
   and payload retained (spec 07). Every other record kind, including the
   document envelope, tokens, token collections and assets without an
   `Unknown` kind, is refused with a diagnostic when its version is newer than
   supported (spec 08). Silent loss is never permitted.
2. **Additive evolution.** A new envelope version may add fields only with an
   empty default that is omitted from canonical encodings when empty, or make
   a previously required field optional when every earlier document keeps its
   encoding. A document that uses no field introduced after version *n* has
   the same canonical bytes as a version-*n* document.
3. **Minimum version.** The envelope version of a valid document equals the
   lowest version whose features the document uses
   (`required_schema_version`). A lower version is refused as
   `MODEL_DOCUMENT_VERSION_TOO_LOW`; a higher supported version is refused as
   `MODEL_DOCUMENT_VERSION_NOT_MINIMAL`. Equal content therefore has one
   canonical encoding and one hash.
4. **Writers normalize.** Operation application sets the envelope to the
   required version before validation, so a transaction that adds the first
   version-2 feature produces version 2 and its inverse returns the document
   to version 1 with identical bytes.
5. **Migrations.** A non-additive change requires a registered pure migration
   function per record kind from each older supported version. Version 2 is
   additive, so no migration function exists yet.

Version 2 introduces `token_collections` and `token_mode_selections`
(RFC 0015), version 3 entity visual properties (RFC 0016), version 4 linked
fonts and text style (RFC 0017) and version 5 component definitions, bindings
and instance state (RFC 0018) and version 6 token bindings on entity
properties (RFC 0019). `MAX_DOCUMENT_SCHEMA_VERSION` is 6; entity and asset
records stay at version 1.

## Compatibility

Existing version-1 documents, fixtures and hashes are unchanged; the workspace
test suite and adapter gates exercise them without regenerated goldens. A
version-1-only reader refuses a version-2 document at decode time because the
new fields are unknown to its strict decoder, which is the spec 08 outcome. A
version-2 reader accepts version-1 documents without migration.

## Security

The rule adds no new input surface. Version checks run after resource
accounting, so oversized collections are refused before validation work.

## Conformance

- Version-1 documents encode without the new fields and with
  `schema_version` 1.
- A transaction adding a token collection yields version 2; its inverse
  restores the exact canonical text and deterministic CBOR bytes.
- Version 2 without version-2 content and version 1 with collections are
  refused with the codes above, as is a version above the supported maximum.
- Each later version has the same byte-exact inverse check in its RFC's
  conformance tests.

## Alternatives rejected

- **Always write the newest version.** Changes every canonical hash without a
  semantic change and breaks byte-stable fixtures.
- **Tolerate unknown fields in the envelope.** Conflicts with strict canonical
  decoding and would let an older writer drop newer data on re-save, which is
  the loss this project exists to report.
- **Per-field feature flags.** Moves version negotiation into every field and
  duplicates the package capability mechanism of RFC 0010.

## Unresolved questions

- Whether package manifests should declare the envelope version as a required
  capability for transport negotiation.
- The first non-additive change and its migration registry shape.
