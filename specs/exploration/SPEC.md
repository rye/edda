# Exploration opportunities and alerts

Status: initial private biology/DSS rule and authenticated opportunity endpoint implemented. Broader valuation, species models and Windows presentation remain future work. `edda-exploration` owns facts/rules; the separate Mac event client owns speech. See the [prototype guide](../../docs/EXPLORATION-ALERTS.md).

## User outcome

As the commander enters/scans a system, identify bodies worth a detailed surface scan or biological investigation, with evidence and explicit uncertainty. Update suggestions as scans supply new facts. No flight automation and no inferred guarantee of bonuses or species.

The user refined the desired outcome toward **explicit-activity assessment**: prioritize observations differently for mining, smuggling or other selected goals, rather than treating scan-complete/classification chatter as the useful end product. This is a future design boundary, not an implemented intent engine or current narration-default change. See [activity-aware POI assessment](../../docs/ACTIVITY-AWARE-POIS.md).

A motivating explicit intent is “investigate an impact site for salvage,” alongside a broader smuggling interest. Treat the immediate destination/goal separately from that broader activity. Neither the signal category nor the user's activity label establishes site contents, ownership or game legality. The current implementation does not persist runtime activity intent; this remains conversational context and a design example.

## Inputs and evidence stages

Use the already-forwarded private journal directly. No EDDN listener, Inara polling or full galaxy import is necessary for the initial local-awareness feature. Do not assume Inara uploads imply an EDDN feed.

- `Location`/completed `FSDJump`: establish confirmed system, visit/session and population context where reported. Arrival alone does not reveal every body's scan details.
- `FSSDiscoveryScan`: body count/progress, not a fully identified body list.
- `Scan`: body identity/type, landability, atmosphere, temperature, terraform state, discovery/mapping flags and optional `WasFootfalled`.
- `FSSBodySignals`: per-body biological/geological signal counts, useful before DSS.
- `SAASignalsFound`: additional mapped signal/genera evidence; do not require post-DSS facts in a pre-DSS recommendation.
- `SAAScanComplete`: record the commander's completed mapping and remove/update the recommendation.
- Later `ScanOrganic`/touchdown observations may enrich private activity; neither generic landing nor a missing field establishes first-footfall status.

Key private bodies by `(commander_id, system_address, game_body_id)`. Preserve unknown, observed false, observed true, observation time and evidence source separately. Missing data from older journals stays unknown. Preserve private/public catalog separation even when identities resolve to public records.

Body signal type/count reports are not an inventory of individually identified POIs. Preserve canonical type and source/time separately from any named-place observation. A system-scoped signal without a body association cannot be attached to the current body by proximity alone. A visited settlement's observed name/coordinates do not establish a complete or current surface list. User-reported UI entries are a distinct evidence source; absent journal fields do not prove those entries do not exist.

## Rules and lifecycle

Start with deterministic configurable rules, not an LLM call per event. Example reason codes: `BIOLOGICAL_SIGNALS_REPORTED`, `LANDABLE`, `NOT_MAPPED_AT_OBSERVATION`, `FOOTFALL_REPORTED_ABSENT`, `VALUABLE_BODY_CLASS`, `TERRAFORMABLE`. Species/yield/value predictions are separate future models.

Merge evidence across events; support signals arriving before/after Scan. Reevaluate only affected bodies. Return candidate, explanation, freshness, confidence and missing evidence. Footfall absence is an as-observed game report, not an everlasting reservation or guaranteed payout.

Current maintainer reports warn that footfall/bonus interpretation is unreliable in populated systems. Known population or missing/uncertain population context must prevent a confident unclaimed/bonus assertion based only on `WasFootfalled=false`. A separate `WasLogged` bio field has also had reported reliability problems; do not conflate mapping, footfall and species discovery.

Historical backfill/replay must rebuild facts without emitting a flood of live alerts. Define a persisted live-session activation watermark and age policy; receipt time alone does not make a historic event live. Stable alert IDs/rule versions and an outbox/client cursor provide retry/dedup behavior. Update or retract suggestions after mapping, system departure, new evidence or policy changes.

## Deployment boundary

Collector stays opaque and unchanged. Server-side commander ingestion/projection interprets the journal; an exploration module maintains private opportunities. A separate outbound-connected Windows notifier, overlay or TTS client can deliver them; the collector does not become a rendering/notification application. A read-only MCP tool could inspect opportunities later, but does not by itself provide a proactive notification channel.

The user selected spoken alerts from the Mac, then explicitly selected a separate event client. The client's `--speak` flag enables local OS speech; the server no longer owns audio and its old flag provides migration guidance. No outside messaging or Windows overlay is authorized by that choice. Playback stays independent of journal durability. Ordinary event confirmations remain distinct from this narrower biology rule.

## Remaining decisions

- Further interruption tuning (per body versus per-system summary); initial voice delivery has a configurable cooldown.
- What counts as interesting: biology, mapping value, terraformability, first-footfall candidates, or a selected subset.
- Conservative handling of populated/unknown-population footfall reports.
- Current private filesystem projection versus a dedicated private PostgreSQL projection/outbox; raw receipt must remain durable independently.
- Explicit private activity/goal representation, scope and lifecycle, separate from observed journal facts and shared public data.
- Which evidence identifies a specific POI versus an aggregate category, and what additional observation is needed before ranking an individual target.
- Activity-relevance rules and confidence: signal labels/counts alone must not infer loot, contraband, ownership, security/legal state, access permission, yield or profitability.

Future assessments should carry intent/evidence/rule versions, reasons, provenance, freshness, missing information and a next observation/action. Changing activity may reprioritize existing facts without rewriting them. Keep the collector thin, keep read-only catalog queries distinct from intent mutation, and avoid automatic public enrichment or chatter tuning in this design-only refinement.

Acceptance covers out-of-order scan/signals, missing flags, populated-system false footfall hints, backfill silence, reconnect/restart dedup, stale component evidence and completion suppression. No assertion may promote private scans into the shared public catalog. Automated audio checks use mocks; audible delivery remains a live device check.

## Evidence checked

Local imported journals contain the Scan, FSS/signals and mapping events listed above, including `WasFootfalled`; no collector schema change is needed. The initial projection handles Scan, FSSBodySignals, SAASignalsFound and SAAScanComplete plus location/population context. Other listed events remain future inputs.

- [Journal exploration event reference](https://doc.elitedangereuse.fr/Exploration/)
- [BioScan maintainer: footfall field support and older journals](https://github.com/Silarn/EDMC-BioScan/releases/tag/v2.11.0)
- [BioScan maintainer: populated-system footfall caveat](https://github.com/Silarn/EDMC-BioScan/releases/tag/v2.12.2)
