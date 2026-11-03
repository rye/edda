S11 actual measurement is not accepted: the exact 10,000-header comparison failed its entire 240-second deadline. No retry, target reduction or resource extension was performed. The generated 100-record development proof passes all three layouts and full identity/query checks. Final source and executable hashes are identical before/after both runs.

The failure transcript contains no completed actual aggregate or phase-of-timeout marker. Therefore it does not identify which model/stage consumed the deadline, nor establish any actual-layout storage total or separate admission timing.

One candidate cause, by source inspection only: S10 Compact read views convert signed bigint addresses to NUMERIC/decimal text; storage::directory filters and joins on those decoded expressions. The physical PK is on coded world/bigint, not the projected text expression. Both S10 write (per-record lookup) and check (every-identity readback) reuse this path. This may limit indexable lookups; no query plan or runtime profile was collected, so it is not a demonstrated cause.

Lead should freeze a focused plan diagnostic or an indexable diagnostic bridge before another actual attempt. The worker did not alter frozen views, indexes, writer, decoder, row count, timeout or resource caps. All three layouts remain test-only, and no capacity/adoption inference follows.
