---
name: edda-data-model
description: Trace or change Edda schemas, source mappings, reconciliation and ingestion boundaries. Use for data-model and processing work, including distinguishing the opt-in tiered galaxy implementation from loaded schemas and active services.
---

# Understand and change the data model

Start with `docs/AGENT-CONTEXT.md` and `docs/DATA-MODEL.md` from the repository root.
Record the checkout/commit. Trace the relevant pipeline rather than loading every
document: raw artifact, adapter, normalized identity, stored observation, winning
projection and API/MCP response. Inspect owning and subsequent migrations plus
Rust queries; a CREATE TABLE alone is not the current read contract.

Preserve these invariants where applicable:

- Game addresses remain lossless unsigned identities. Body IDs are system scoped.
  Provider IDs, names and market IDs differ. Retain world separation and reject
  ambiguous name resolution.
- Source observation, receipt and import times differ. Missing fields and absent
  members do not prove deletion. Explicit empty/zero semantics are adapter-specific.
  Reuse existing reconciliation/tie rules.
- Body materials and landability refer to the same selected observation. Retain
  alternative source evidence and coverage; absence is not nonexistence.
- Raw journals and companion envelopes retain private authority. The tiered
  branch's unified normalized market contract has a narrower explicit scope.
- Catalog coverage, market coverage, index completion and detail retention are
  independent. Do not feed a new global directory into old EDDN admission without
  an explicit contract change.
- Commit stored work before publishing progress covering it. Preserve idempotent
  replay, artifact/revision bindings, bounded decoding and backpressure.
- Historical migration checksums and prepared identities stay immutable. New
  semantics need additive/versioned changes and compatibility evidence.

For tiered work, use the main checkout and its local contract/acceptance
register. The former integration branch is consolidated here; do not create or
switch to another implementation worktree. Do not invent contract equivalents or
assume the included migrations ran against an actual database. Before changes
across seams, make the affected identities, winner rules, coverage/query behavior
and migration path concrete.
Coordinate ownership if workers are already involved; this skill does not itself
request delegation or another checkout.

Verify meaningful behavior using synthetic evidence: conflicting observation
order, unknown versus empty, unsigned identity, age, replay or transaction
boundaries as applicable. Follow `AGENTS.md` for formatting and server consent.
Implementation approval is not substantial live import or cutover approval.
