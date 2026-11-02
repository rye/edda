# P9 allocation intake record

Read-only worker inspected immutable223638234fd57d6dd8b051ad61740bacad5a97a7.
Its checkout remained78eeeb94858da60b3e9e90a7449fd1fc9b7ea2a5 with only the
previously recorded test wiring. No edits, builds, database/service actions,
payload reads or resource creation occurred. This note summarizes that supplied
source inspection; it is not a separate execution or physical measurement.

The lead accepts these constraints for subsequent contract work:

- Start with one cohosted prepaid owner epoch under operator quiescence; do not
  build an unbounded live reservation broker or ask for another user budget.
- Preserve strict VerifiedCharges/load_market_ledger/audit_allocation interfaces.
  Add R through staging=S+max(D-min(SQLbefore,SQLafter),0)+R, with overall_other
  still F-D-E+remaining_download+20GiB. R enters both caps once. Physical E excludes
  this non-filesystem reservation; backend64MiB reserve remains independent.
- Bind complete finite configuration and compiled context/allocator profiles,
  installation/database identity, epoch and prepaid peak to exact ledger bytes.
  A matching sidecar alone is not owner or physical allocation authority.
- Initial activation/increase must quiesce/drain old producers/consumers, cached
  GUC/ledger values and in-flight work. Publish charged ledger before matching
  sidecar; keep R constant in every refresh for that epoch. The producer lock alone
  cannot make a still-valid old lower-charge ledger safe.
- Require stable namespace exclusion and a durable active latch. PID, socket or
  lock loss, queue closure, Drop and copied/restored receipts cannot authorize
  takeover/lowering while old buffers/workers may remain. Cleanup failure retains
  the charge; replacement overlap must already fit or await quiescence.
- Reuse startup's audited tiered market-query pool and SELECT-only allocation
  audit as a separate port from sql_backend's private Ingest/OnlineArchive owner.
  Existing Reader/Interest/market-query raw permissions must not widen; helpers
  never grant privileges. App currently has no allocation port.
- A supported allocation envelope is a genuine unresolved blocker: cover index/
  fence/profile/Arc/channel/reply/original ownership, decoder/page/segment scratch,
  allocator overhead/retired arenas and replacement/output/send lifetimes.
  Logical limits, sampled RSS and object Drop do not prove physical coverage or
  reclamation. Unknown coverage refuses; no numeric operational R was proposed.
- Future proofs need formulas/refusals, interrupted publication and old ledgers,
  two-process contention/copied receipts, abandoned/blocked workers and retained
  outputs, restricted allocation audit/raw denial, restore/new-epoch quarantine.
  Proposed bounds were64 generated records/2MiB per artifact, one256MiB sampled
  owned cluster/120seconds each. None of those proposed fixtures were run.

The implementation following this intake releases only arithmetic and bounded
wire data in CONTEXT-PREPAYMENT.md. Physical profile, owner/publication ports,
consumer startup, lifecycle and operational approval remain separate gates.
