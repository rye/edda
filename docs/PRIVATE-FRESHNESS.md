# Optional private source-age policy

`eddington ingest-api --private-source-max-age-seconds 3600` enables read-time
staleness for context, inventory and body evidence. The flag accepts a positive
32-bit integer number of seconds; zero and out-of-range values fail argument
validation before startup. Omit it to retain unknown staleness and a null policy.
Keep the flag in the launch configuration to use it after restart.

Each response reports the selected policy:

```json
{"freshness_policy":{"version":1,"basis":"source_observation_age","max_age_seconds":3600}}
```

Version1 means `stale = source_age_seconds > max_age_seconds`. An observation
exactly at the maximum is within the selected age window. A false flag only
means its reported source time is within that window; it does not establish
independent game-server truth, count completeness, a current flight position or
absence of later activity. Receipt age never supplies or substitutes source age.

- Context's `stale` and confirmed location `observation.stale` describe the same
  last confirmed movement evidence.
- Inventory `category_status.<category>.stale` is computed independently from
  each category's evidence. A new Encoded event cannot refresh old Raw evidence.
- Body system/reference/name/scan/signal `observation.stale` values each use
  their own source age. A recent approach cannot refresh an older scan.
- Inventory/body top-level `stale` remains null because those snapshots combine
  facts with different clocks. Inspect the individual category/observation flags.

Missing, invalid, out-of-range and future source ages remain null staleness even
under an explicit policy. No future clock is clamped to fresh. Count completeness,
confidence, receipt clocks and transport gaps remain separate: a complete applied
inventory can be stale, and an incomplete prefix can still contain a recent
observation. There is no implicit policy selected from receipt time.

The setting is applied after the existing authorized filesystem/SQL read path.
It does not mutate checkpoints, parser versions, source clocks, counts, raw
history or SQL authority. It does not alter minimum-interest admission, public
coverage, SSE, opportunities or alert/speech eligibility. These other policies
retain their existing explicit contracts. No live service is reconfigured by
this implementation.

## MCP projection

The context, inventory and body tools retain only recognized version1 policy
fields with a positive u32 maximum and the exact source-age basis. Additional
nested fields are discarded. A missing, malformed or unsupported policy makes
retained staleness flags unknown; source ages/counts remain available. Invalid
source timestamps in context/body observations also clear upstream asserted
freshness rather than
borrowing a recent receipt. These checks preserve the private field allowlists.

## Verification

Boundary tests cover age below/equal/above the maximum and future, unknown or
inconsistent ages despite fresh receipts. Actual API startup refuses zero
before state creation. A parser3 process proof combines old Raw/location/approach
evidence, a source-less scan and future Encoded/signal observations; it verifies
per-evidence flags and unchanged counts/evidence after restart without a policy.
Owned SQL API proofs cover stale-but-complete parser3 inventory, invalid source
times under a configured policy, checkpoint hash preservation and restart.
Actual MCP subprocess checks retain the recognized policy and stale inventory
flag, remove private policy fields and clear invalid-source freshness. Additional
unit checks refuse unsupported/absent policy freshness without removing ages.

Integrated acceptance passed architecture checks, strict workspace Clippy and
250 ordinary tests (202 explicit acceptance cases remain ignored in that lane).
All eight owned SQL API process tests passed. After the final root-scope
projection refinement, all five MCP protocol tests and scoped strict Clippy
passed again. Private integrated evidence:
`.eddington/results/source-freshness-fast-2026-10-31.log` and
`source-freshness-sql-process-2026-10-31.log` in the same directory.
