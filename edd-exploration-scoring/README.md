# Exploration scoring

Pure Rust journal evidence joins and explainable investigation priorities. This crate owns the rules; transport, freshness policy, narration, speech, and delivery belong to callers. It does not access the network, database, game files, or audio.

`assess(&BodyEvidence)` returns independent cartography, biology, and materials categories. `assess_with_target` additionally prioritizes a specifically requested material when observed. `ScoringState` joins Scan, FSSBodySignals, SAASignalsFound, SAAScanComplete, and ScanOrganic events within one system, capped at 128 bodies. ScanOrganic uses its numeric `Body` field. `Assessment` is serializable and includes rule version, reasons, unknowns, suggested action, and an optional priority equal to the largest actionable category score.

Scores are heuristics for deciding where to spend attention, not credit estimates, probabilities, or cross-activity profit comparisons. Missing evidence is `None`, distinct from an observed zero. Tiers are low (0–29), moderate (30–69), high (70–89), and exceptional (90–100). Only actionable scores of at least 70 produce alerts. Stars remain informational because they do not call for DSS mapping.

## Rules, version 1

Cartography: terraformable water world 100; Earth-like 95; terraformable high-metal-content 85; water/ammonia world 80; terraformable rocky world 75; ordinary HMC/class-II gas giant 25; metal-rich 20; rocky/rocky-ice/icy 5; other observed types 10. An explicit `WasMapped=false` adds five, capped at 100, as a conditional first-mapping candidate. `WasMapped=true` means someone mapped it, not that this commander has. A recorded commander DSS completion removes the mapping action. Missing terraformability/mass remain explicit unknowns. No monetary estimate is made from this ranking.

Biology: positive signal counts score `20 + 10 * min(count, 6)`; an explicit zero scores zero. Thus five or more signals merit investigation, while a known valuable species can promote a single-signal body. Landability must be confirmed before issuing an action. Before DSS the action is mapping; after mapping/genus detection it is surface sampling. Genera and habitat never assert an exact species. ScanOrganic Log/Sample identify a species; Analyse completes it. Completion is monotonic, and sampling all reported species removes further sampling actions.

The deliberately small confirmed-species price catalog currently covers Stratum Tectonicas (19,010,800 Cr), Fonticulua Fluctus (20,000,000 Cr), and Fonticulua Segmentatus (19,010,800 Cr). An unfinished identified catalog species produces score 95. The reported credit subtotal includes only those identified unfinished species, excludes every unknown species, and is not earned money. It excludes first-logged, Powerplay and sale modifiers. `WasFootfalled=false` never adds a score or guarantees a bonus.

Materials: a reported rare engineering material scores 20 below 1% or 40 at/above 1%; a known material list without these rares scores 5. The rare set is polonium, yttrium, technetium, ruthenium, tellurium, and antimony. These scores never interrupt routine exploration by default. A specifically requested material observed at a valid positive percentage on a landable body scores 75. Cargo-mining commodities are not inferred from engineering-material percentages or location counts. Composition and mining-location counts never increase cartographic or biological value. Neither mineral percentages nor location counts establish harvest yield or market profit.

## Delivery contract

`observe` returns assessments, unacknowledged alerts, required evidence timestamps, and an eligibility key. Callers must validate all timestamps before live speech. Unrelated signal categories cannot refresh biological evidence time. A scan replaces scan properties; missing properties become unknown. Alerts repeat only for a new action or a score increase of at least 20. `acknowledge` records delivered categories/actions, including prior actions to avoid cycling alerts as samples complete. Eligibility keys change on action/value changes and disappear when work is complete, allowing callers to retract queued or active speech. System changes and `clear` remove retained bodies. Material focus survives `clear`.

For example, a rocky, non-terraformable, landable ammonia moon with six biological signals and 1.149% yttrium scores cartography 5, biology 80, materials 40. Its useful lead is biology; there is no asserted species payout. After DSS, suggest sampling instead of another map.

Replay journal JSON events (one per line) without a server:

```sh
cargo run -p edd-exploration-scoring --example replay < events.jsonl
```

## Rule sources

Checked 2026-10-31. These sources establish game mechanics and catalog values; the priority scores and alert thresholds above are Eddington product choices.

- [Frontier journal manual v38](https://hosting.zaonce.net/community/journal/v38/Journal_Manual_v38.pdf): Scan, SAASignalsFound, ScanOrganic, SellOrganicData.
- [EDMC-Pioneer valuation rules](https://github.com/Silarn/EDMC-Pioneer/blob/main/src/pioneer/body_calc.py): world-class and terraformability value relationships. Eddington does not copy its valuation formula or claim equivalent payouts.
- [EDMC-BioScan Stratum catalog](https://github.com/Silarn/EDMC-BioScan/blob/master/src/bio_scan/bio_data/rulesets/stratum.py) and [Fonticulua catalog](https://github.com/Silarn/EDMC-BioScan/blob/master/src/bio_scan/bio_data/rulesets/fonticulua.py): confirmed species base values; genera/habitat do not establish species identity.
