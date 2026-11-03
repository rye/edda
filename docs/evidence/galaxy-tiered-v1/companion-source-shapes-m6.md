# Companion source-shape audit M6

Delegated read-only result against lead6cff0b8bdbeec2b6fa330a3847f83fdf9024047c.
The worker read primary public sources in memory and pinned the bytes below. The
lead records that supplied result; this note is not an independent re-fetch or
execution attestation. No licensed source was vendored, and no game/private
payload, retained report, database or service was accessed. Worker checkout stayed
atb57a486 with only its known validation wiring. An initial broad Git search
returned committed synthetic evidence excerpts; subsequent reads used named
contracts/source. This deviation grants no broader payload access.

## Findings and lead disposition

1. **LoadGame version fields exist, but absence is tolerated by the inspected
   consumer.** Frontier v38 lists language/gameversion/build and its changelog
   dates their addition to Odyssey Update5 (July2021); v34 also lists them. An old
   example omitting them is not evidence of absence. Pinned EDMC attempts version
   extraction at Fileheader and LoadGame and suppresses missing LoadGame keys;
   earlier header version state may survive while location/station state resets.
   R30's required classifiable LoadGame is therefore a conservative availability
   restriction. **Keep the frozen rule.** Header inheritance on absent fields
   needs a separately reviewed mapping revision, with supplied contradictions
   still deferring. [Frontier v38 §§1.1/3.8](https://hosting.zaonce.net/community/journal/v38/Journal_Manual_v38.pdf),
   [v34 §3.8](https://hosting.zaonce.net/community/journal/v34/Journal_Manual_v34.pdf),
   [pinned EDMC monitor](https://github.com/EDCD/EDMarketConnector/blob/056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2/monitor.py#L567).

2. **EDMC's Live policy uses a semantic-version4.0.0 threshold**, accepting
   coercible later4.x. Missing/unparseable values do not classify Live. Alpha/beta
   detection is separate, and the EDDN plugin uses test schemas for beta traffic.
   This is a consumer policy, not Frontier's permanent world/version guarantee.
   The audit did not establish which later minor versions current clients emit.
   **Keep R30's explicit numeric3.8/4.0 support boundary; unsupported future
   versions defer.** No silent future-version threshold is adopted.
   [Pinned monitor](https://github.com/EDCD/EDMarketConnector/blob/056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2/monitor.py#L2553),
   [pinned EDDN plugin](https://github.com/EDCD/EDMarketConnector/blob/056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2/plugins/eddn.py#L889).

3. **Exact journal/file Market timestamp equality is not established.** The
   manual's example pairs an Outfitting notification with a differently timed
   Market file. Pinned EDMC's notification branch opens the corresponding file
   and exports its own timestamp/identity, without an explicit timestamp/MarketID
   equality check or dedicated freshness retry loop in that branch. **Keep exact
   normalized equality as a declared conservative association policy.** A mismatch
   defers availability; no tolerance, current location or label substitution is
   inferred. [Frontier v37 §8.17](https://hosting.zaonce.net/community/journal/v37/Journal_Manual_v37.pdf),
   [pinned notification branch](https://github.com/EDCD/EDMarketConnector/blob/056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2/plugins/eddn.py#L2488),
   [pinned commodity export](https://github.com/EDCD/EDMarketConnector/blob/056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2/plugins/eddn.py#L849).

4. **Address-bearing station anchors support the current policy.** Docked
   documents MarketID/SystemAddress; docked Location documents SystemAddress and
   station/market identity. The inspected Market notification/file sections do
   not document a mandatory SystemAddress. **Retain the historical station anchor**;
   optional file/event addresses are consistency checks. Remote/on-foot/carrier
   cases without sufficient anchor evidence remain unsupported. Labels and a
   commander's current XYZ cannot supply missing original evidence.
   [Frontier v37 §§4.2/4.12/8.17](https://hosting.zaonce.net/community/journal/v37/Journal_Manual_v37.pdf).

5. **File-scoped version evidence is documented; absolute session invariance
   is not.** A heading identifies the producing version/beta and continuation files
   have headings. The manual does not establish invariant world/version across
   every LoadGame within a file; EDMC refreshes at LoadGame. **Keep immutable
   file/header binding, resets and contradiction refusal.** Same-world version
   variation, omitted versions, beta/future versions and continuation headers
   remain explicit acceptance cases for any later mapping change.
   [Frontier v38 §2.2](https://hosting.zaonce.net/community/journal/v38/Journal_Manual_v38.pdf),
   [pinned monitor](https://github.com/EDCD/EDMarketConnector/blob/056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2/monitor.py#L596).

## Reported pins

| Input | Pin |
| --- | --- |
| EDMC commit (2026-10-24) | `056cab9b3bfcbb3e02e89b8e232b3df7dd17f8d2` |
| monitor.py Git blob | `b28adb44ca50a93a9fcc032feccfddbd605a9b3a` |
| plugins/eddn.py Git blob | `780d5885ed7f5241cf4ecc660601aa398e0d4109` |
| Frontier v38 PDF SHA256 | `931b7d3a75b8ee4c59ae57139cb4ef8f6b6d9acbed09d7938813e7b4eb5041af` |
| Frontier v34 PDF SHA256 | `c7e32eba0d500022c2d0ee25797f47a57e15f94069a1f405c6b0bf2cdb557337` |

The worker observed a web-cache/pinned-code difference and based code findings on
the pinned fetch. No hash for v37 is supplied, so this note makes no v37 exact-byte
attestation. Source semantics are evidence scope, not game authentication. No
mapping, neutral set, privacy, wire, budget, normalization or activation changes
follow. Authority/enumeration, reservations/scheduling, immutable attempts,
receipts/files/transport and coherent backup gates remain open.
