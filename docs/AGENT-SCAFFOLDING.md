# Agent scaffolding: conversation findings

Reviewed 2026-11-07. This analysis sampled relevant user/assistant messages from
six local project conversations, including early decisions and the latest tiered
implementation messages. It is not an exhaustive audit of every tool call or
every conversation. Claims were cross-checked against main `c98d854`, bounded
local artifact metadata and the separate tiered branch's decision register.
Private payloads and credentials are intentionally excluded.

Consolidation update, 2026-11-09: V1 source and aggregate census evidence are now
in main. The discussion below records the earlier branch separation; current
routing is in `AGENT-CONTEXT.md`, and it no longer requires another worktree.

## Opportunities supported by the history

**Choose all relevant evidence paths.** In the
<t3-thread://v2/5967b20f-4067-4a96-a0c0-a87292e65d39/5d3c0ede-cade-4d0f-b27a-176ebbb1f0d8>
conversation, a commodity plan used an October 18 public market result while a
November 1 private `Market.json` observation existed. The correction required
`list_market_snapshots` and `get_game_file`. The user then needed clarification
that “public search” meant local Eddington data, not Inara. The query skill now routes
to both sources and distinguishes stock zero, missing stock and stale evidence.
This is an immediate workflow improvement; it does not implement the future
unified resolver.

**Make checkout and implementation status explicit.** The
<t3-thread://v2/5967b20f-4067-4a96-a0c0-a87292e65d39/ff2d0024-9b96-4517-8da0-1e3518e92357>
conversation ends with the user rediscovering that V1 lives in another worktree.
The new entry point names the branch and separates current gzip batches from
proposed spatial packed/unpacked storage. It directs agents to locate the actual
worktree rather than reuse an obsolete temporary path. The latest estimator was
reported running, so its final totals remain unverified here.

**State the requested capacity scenario before measuring.** In the same thread,
the user asked about whole-galaxy storage but initially received small layout
experiment savings and current free-space figures. The final clarification asks
for region-only index, whole-galaxy index and regional full-details estimates.
The datasets skill separates these scenarios, payload versus database bytes and
project ceiling versus available disk. It calls out omitted large records and
partial scans so agents do not turn bounded fixtures into a capacity claim.

**Keep a durable dataset register.** The
<t3-thread://v2/5967b20f-4067-4a96-a0c0-a87292e65d39/2d347175-7d0d-45ec-af53-215bb790870c>
conversation repeatedly reconstructs the dump, current schema and loading budget.
The user explicitly permitted in-memory inspection while withholding live loading.
The inventory now records source pins, hardlinks, checkpoints, samples, archives
and private evidence locations with separate availability/processing/coverage
claims. It avoids a costly new source scan for basic orientation.

**Route by component and date.** The initial messages of
<t3-thread://v2/5967b20f-4067-4a96-a0c0-a87292e65d39/4128143b-46c0-4065-9d25-73ed987eb488>
accurately described EDDN and automatic acquisition as absent at that time. The
current checkout implements them. An agent reading only old source specifications
could repeat that historical answer today. The context/model guides route to the
new owning crates while preserving the narrower prepared-source contracts.

**Use concrete handoffs without carrying temporary machinery forward.** The
<t3-thread://v2/5967b20f-4067-4a96-a0c0-a87292e65d39/2322b83f-ca2b-4055-ab0a-fbf2eb488175>
and
<t3-thread://v2/5967b20f-4067-4a96-a0c0-a87292e65d39/0b7a40b0-0e74-4d16-823d-20e683c06d39>
handoffs identify conflicting schema assumptions, missing acceptance gates and
scope ambiguity. The model skill preserves contract ownership and verification
boundaries. It does not turn those tasks' delegation plan or temporary database
permission into a universal rule. The later “PG slot” exchange also shows why
user-facing updates should name the actual temporary database work plainly.

## Delivered structure and maintenance

`AGENTS.md` keeps universal working agreements and routes into three small skills
under `.agents/skills/`: query evidence, trace/change the model, inventory/estimate
datasets. `AGENT-CONTEXT.md` routes documentation; `DATA-MODEL.md` describes
ownership and processing; `DATASETS.md` holds dated evidence. Existing detailed
contracts remain authoritative within their component scope.

Refresh the inventory after acquisition/import/cutover, and update the model map
when ownership or read behavior changes. Update the entry point when the tiered
branch is integrated. Keep operational counters in ignored reports rather than
continually enlarging always-loaded instructions. Future improvements should be
driven by another observed failure; avoid adding speculative rules or a second
parallel schema manual.
