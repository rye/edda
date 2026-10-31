# Activity-aware body and POI assessment — design refinement

Status: future design, not an implemented intent engine or change to current narration defaults. The current priority remains the MCP bridge. This note records the user's preference for useful, activity-specific assessment over repeated classification/scan-complete chatter.

## The question to answer

“Given what I am trying to do, is there something on this body worth investigating, and what do we actually know about it?”

Mining, smuggling, exobiology and engineering-material collection can prioritize different evidence. A generic “rocky and landable” summary is not enough to establish usefulness for any of those activities. Activity is a private, explicit user intention; it must not be inferred as fact merely because the commander approaches a mining location, has cargo, or recently scanned a body.

The motivating session example is explicit: the user is heading to an impact site to investigate salvage, with a broader interest in smuggling. Those are related but distinct intentions. The destination is user-reported context; it is not established by a generic Human signal count. The presence of an impact site does not establish what salvage is there, whether it belongs to anyone, or whether any item or action is illegal in the relevant game context. An assessment can use the explicit goal to ask for or surface the next useful observation—such as actual reported contents—without turning the broader interest into an invented fact about this site. No runtime intent subsystem currently stores or acts on that example.

## What the journal evidence currently gives us

Inspection of the relevant imported scan/signals shows that body-level SAA reports can provide canonical type/count pairs such as:

```json
{
  "event": "SAASignalsFound",
  "BodyName": "Example 4",
  "BodyID": 15,
  "Signals": [
    {"Type": "$PlanetaryMiningLocation_Name;", "Count": 12},
    {"Type": "$SAA_SignalType_Human;", "Count": 1}
  ]
}
```

This example is illustrative and omits private journal identifiers. It describes reported **categories and counts**, not thirteen individually identified places. The relevant inspected SAA event did not contain individual POI names, per-site identifiers, latitude/longitude, loot, ownership or legality. A “Human” category does not identify an impact site. Missing impact-site detail in this journal event does not contradict a richer list visible in the game's UI.

Other event shapes carry different evidence. Named `FSSSignalDiscovered` observations in the same system are system-scoped when they have no body ID; proximity or a matching system alone does not attach them to a particular moon. `ApproachSettlement` can include a visited place's name, body ID and surface coordinates, but an old visit is not an exhaustive, current list of that body's POIs. Repeated names are not necessarily globally unique site identities.

The current code preserves raw journals, summarizes some signal types for narration and derives a narrower biological DSS suggestion. The private body-context increment adds `GET /v1/commander/body-context`, authenticated with the ingestion API bearer token. It rebuilds from the durable archive and retains at most 128 body dossiers in the current confirmed system. Each response includes the current approached/arrived/landed/reported body and the separately identified last scanned body, with journal event sequence and observation time. Neither is a UI-selected target; selection is explicitly unsupported.

The dossier contains nullable facts from the latest retained `Scan` and the latest FSS and SAA signal reports separately, with at most 32 categories per report. Canonical mining, Human, geological and biological categories remain distinct; missing fields remain unknown, and counts do not become individual POIs. `LeaveBody`, `Liftoff` or `StartJump` clears the current-body reference; a confirmed system change resets all retained body facts. A fresh `Location` replaces the current reference only when it actually reports a body ID; stations do not become planetary body dossiers. Historical scan evidence can remain after leaving a body. Bounds, partial coverage and unavailable public-catalog enrichment are explicit. This increment performs no public query, intent assessment, alert or public promotion. It is implemented code and requires a server build/restart before becoming available in a running instance.

There is still no general POI inventory. The public sample `BodyObservation`/material model is also not a named-surface-site or loot model.

## Keep four facts separate

| Evidence | Can support | Must not imply |
|---|---|---|
| Body type/count report | “This body reported twelve planetary mining locations at that observation” | Twelve named, located, currently reachable or valuable targets |
| Named system signal | “A signal with this name/type was reported in this system” | Membership in a particular body's surface list without an explicit association |
| Observed surface place | “This place was visited/reported on this body at these coordinates” | Current persistence, exhaustive coverage, contents or legal access |
| User's UI observation | “The user reports this label/list in the current UI” | A field present in the journal or an independently verified public-catalog fact |

Future provider data may add evidence, but its source, field semantics and observation age remain separate. A localized label is display data; canonical journal keys drive classification. Planetary mining locations, system resource-extraction signals and ordinary planetary material percentages are different observations.

## Private intent boundary

A future `ActivityIntent` should have a commander-scoped ID, activity/goal, optional desired materials/items, user constraints, scope (session/system/body/plan), author/source instruction, version and active/paused/completed/superseded state. An explicit user instruction can create or update it. An inferred activity remains a proposal rather than silently becoming authoritative intent.

Intent belongs with private commander context, separate from immutable journal facts and the shared public catalog. It should survive a session when the user wants to resume a plan, while keeping its age and status visible. A new intent version can change assessment priority without rewriting source observations. The Windows collector remains an opaque transport; it does not interpret activity or decide which POIs matter.

## Assessment boundary

A future assessment consumes explicit intent plus available body/site observations and emits ranked **suggestions**, with:

- The intent version, body identity and evidence/rule versions used.
- The reported category or identified place being considered; no invented per-site instance.
- Reasons for activity relevance, evidence source/time, uncertainty and missing fields.
- Any verified constraints that affect relevance, with unsupported values left unknown.
- A useful next observation/action, such as checking the navigation list for individual locations when only aggregate counts are available.

For a mining intent, a reported planetary-mining category can justify an investigation suggestion. It does not establish available commodities, extractable quantity, engineering-material yield, ownership or permission. For a smuggling intent, the same count cannot establish contraband, salvage contents, security response or a profitable route. Those require independent, current evidence and explicitly versioned domain rules; the assessment should say what is missing.

Rank known category matches and evidence quality before speculative rewards. Do not rank individual POIs by “nearest” when there are no per-site coordinates/distances. Surface coordinates, when observed, remain a different coordinate system from galactic light-years. Treat transient or historical places as dated observations, not permanent guarantees.

An aggregate report can therefore support a body-level suggestion such as “mining locations are reported here; inspect the list for a suitable target,” while a named, associated place can support a more specific suggestion. Neither should fabricate impact-site details or claim that the journal covers every UI entry.

## Presentation and scope

Event confirmations prove that the stream is working. Activity-aware assessment is a separate product behavior: it should announce a meaningful change in usefulness, not every unchanged scan/classification. Intent changes, new evidence and completion can update or withdraw a suggestion, with replay/cooldown/dedup behavior kept explicit. This note does not tune current chatter or add new automatic audio.

MCP may later expose an assessment to the user/assistant. Changing saved intent is a distinct private mutation contract, not an incidental effect of a read-only catalog query. No automatic public provider query, UI scrape, journal-to-public promotion, route optimization or loot/legal inference is authorized by this design note.

See [exploration boundaries](../specs/exploration/SPEC.md) and the [existing prototype](EXPLORATION-ALERTS.md).
