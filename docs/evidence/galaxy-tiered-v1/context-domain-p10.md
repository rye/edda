# P10 allocation-domain feasibility intake

Read-only worker inspected immutable c8875236ced1031d4d86815162f742d35b1946ad.
Inventory remained at 78eeeb94858da60b3e9e90a7449fd1fc9b7ea2a5 with only known
three-line test wiring. No merge, edit, build, test, database/server or payload read
occurred. This note summarizes supplied source inspection, not new execution.

The useful next seam is R36's retained fixed Slot backing store. Slot/Pattern/Clock
have no nested heap owner; index metadata is fixed, while the borrowed fence's
strings/Arc remain external. A typed mapped initialized prefix can preserve native
borrowed enumeration. A general byte arena is not a drop-in Slot store, and copying
already allocated raw pages merely adds overlap. No second slot codec is warranted.

R38 artifact bytes, decoder records/cache/locators/page clones, R39 segment record
clones and semantic scratch, R40 channel/Arc/generic replies and caller-retained
outputs remain outside. Cache replacement may allocate before the old cache drops;
clipped pages still allocate more than selected results. Work counters are not
physical allocation measurements. These boundaries must remain explicit unknowns.

A truthful mapping component claim bounds requested page-rounded span and initialized
access, not resident pages/RSS/quota, kernel overhead, future page faults or reclamation.
Whole-profile support still requires accepted bounds/enforced ownership for every
external/transient/retired/output/runtime component, overlap, fresh aggregate admission
and actual epoch exclusion. One mapping can satisfy only its own component entry.
Old/replacement mappings remain separately charged; Drop/handle loss is no refund.

The worker proposed source changes only in index storage and focused tests for that
first seam; raw-reader/authority ports need not change. OS guarantees were explicitly
unverified in that source-only intake. Lead separately checked public primary
OS/Rust references for its prototype; no physical profile or numeric R is approved.
