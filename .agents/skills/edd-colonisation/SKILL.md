---
name: edd-colonisation
description: Plan Elite Dangerous colony facilities, strong/weak market links, high-tech outfitting, agriculture and local construction supply using researched mechanics and Eddington observations. Use for system-development decisions rather than routine commodity shopping or storage implementation.
---

# Plan colony development

Read `docs/COLONISATION.md` from the repository root. Use
`.agents/skills/edd-query-data/SKILL.md` for Eddington evidence retrieval. For HIP 76875,
read the user's durable `docs/plans/HIP-76875.md` before proposing construction.
Use ignored `.eddington/plans/` for transient observations and supporting evidence.
Preserve user objectives and corrections; distinguish them from general mechanics.

## Reconstruct before asking

Recover earlier facility selections, intended bodies, slots and rationale from
available conversations. Use project-scoped history search/read first. If older
relevant chats are absent there and local session history is available, inspect
only relevant user/assistant messages; do not dump tool logs, secrets or unrelated
history. An assistant recommendation is not a user's confirmed selection.

Use Eddington to confirm current system and exact construction-site identity. Search
depot sites before assuming a shortened site name matches. Check observation
time and completion report; a plan to finish today is not completion evidence.
For public body lookups, retain body identity/parent evidence and coverage limits.
Do not infer station build variant from a construction-site label alone.
To choose a system in the first place, use `galaxy_colonies` and give the reasons
behind its scores.

If history and current public projections disagree about a port's type or parent,
retain both and resolve against explicit selection/completion/docking evidence.
Ask only for missing information not recoverable through available sources.

## Turn goals into a plan

Record ordered goals: market specialization, broadly useful outfitting, local
construction supplies, agriculture or another economy, and travel effort. Check
whether outfitting is already active before recommending service unlocks.

Separate system-level stat improvement from a local link. Draw a body/port/support
map; a nearby moon is not the same local body. Identify protected target economies
and what later weak links could change. Check surface/orbital restrictions for
each desired construction commodity rather than promising self-sufficiency from
an economy label. Identify supply variety and replenishment throughput separately.

Compare a small number of concrete next builds. Include exact type/variant/body,
point ledger, prerequisite evidence, scarce slots, recipient markets, expected
benefit, locally available inputs, residual imports and confidence. Preserve
future supply sites when the immediate priority is outfitting. A candidate that
raises tech elsewhere must not be described as strongly linking to headquarters.

Prefer source-backed mechanics over intuition about building names. Recheck
current patch information for changed rules, following the reference's source
index. Respect disagreements in point tables or planner guesses: obtain the
selected in-game preview before presenting an exact executable ledger. Do not
promise module classes, quantities, growth dates or full independence without
evidence. Do not silently repeat historical mistakes from the retrieved chat.

## Persist and verify

Maintain the user-requested durable plan in `docs/plans/` with goals, confirmed
versus proposed facilities, reserved slots and remaining decisions. Keep transient
stock, depot counts and detailed telemetry in ignored `.eddington/plans/`. Do not copy
raw journals or companion envelopes into tracked files. Generalize only a
demonstrated correction into the mechanics reference.

Define a post-build check: completion, points, actual links/economy vector,
services, market snapshot and outfitting/shipyard changes. Report the useful next
step and its rationale now, labeling any unresolved gate. Advice and research
do not authorize in-game construction, demolition, third-party plan publication,
server actions or bulk data loading.
