# Regional extraction prototype

The Rust `edd-region-prepare` command adds bounded public API acquisition:

```sh
cargo run --quiet -p edd-importer --bin edd-region-prepare -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/region-work \
  --resource-bytes 67108864 --resource-seconds 120 \
  --center-system 'HIP 76875' --radius-ly 30 --max-systems 24 \
  --output-dir /path/to/measured-sources/hip76875-30ly
```

It prepares nearest reported systems from EDSM's public sphere API and body
endpoints, with a maximum of 64 systems, 16 MiB per response and 128 MiB of
source bytes. Requests are serial and spaced at least one second apart.
Redirects and automatic retries are disabled. The API radius limit is 100 ly;
this bounded path cannot establish the planned complete 150 ly coverage.
`--radius-ly 0 --max-systems 1` prepares only the center system. Existing output
directories are refused. Normal preparation requires previously configured,
attested resource roots and a fresh physical observation. It reserves private
resource capacity, checks a finite deadline and revalidates before atomic
publication; it performs no public catalog loading. No query invokes this
command. See [acquisition resource admission](ACQUISITION-RESOURCES.md) for setup
requirements, explicit development compatibility and failure recovery.

Each `extracts/NNN` directory uses the existing checksummed loader format;
`region-manifest.json` records request URLs/digests/retrieval times, bounds,
reported and selected counts. Every artifact remains explicitly partial.
Load a prepared system using the existing Rust catalog command:

```sh
cargo run --quiet -p edd-catalog-cli -- --database edda-dev load \
  --extract-dir /path/to/measured-sources/hip76875-30ly/extracts/000
```

The real one-system Rust proof at
`.eddington/regions/hip76875-rust-single-system` prepared 45 HIP 76875 bodies;
its extract is loaded in edda-dev. Regional sphere/cube calls returned HTTP 503
during verification, so no surrounding-region acquisition is claimed.

The original local-file extractor remains available below.

New normalized extracts use format version 2, preserving optional provider IDs
and unresolved game identities. The catalog accepts versions 1 and 2. The outer
regional acquisition manifest has its own version and is not the normalized
extract schema. This does not change the Windows journal transport contract.

`edd-importer` reads public source files locally, applies an exact Cartesian radius test, and writes normalized system/body/material observations. It does not download sources, build PostgreSQL tables, query a compressed dump interactively, or change commander state. The collector has no new dependencies.

## Run on the acquired samples

From the repository root, choose an output directory that does not already exist:

```sh
cargo run -p edd-importer -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/spansh-work \
  --source spansh \
  --input .eddington/sources/spansh-prefix-sample.json.gz \
  --center-file .eddington/sources/edsm-center-system.json \
  --radius-ly 150 \
  --source-label spansh-prefix-256-systems \
  --output-dir /path/to/measured-sources/spansh-demo
```

The acquired Spansh sample contains 256 complete records, none within 150 ly of the saved reference. A zero-result output is expected and explicitly partial. Do not substitute the incomplete `spansh-galaxy-prefix.gz.part`: that file is not a valid completed gzip dump.

For the public EDSM system/body response pair:

```sh
cargo run -p edd-importer -- \
  --database edda-dev \
  --resource-staging-dir /path/to/measured-staging/edsm-work \
  --source edsm \
  --input .eddington/sources/edsm-center-bodies.json \
  --public-system .eddington/sources/edsm-center-system.json \
  --center-file .eddington/sources/edsm-center-system.json \
  --radius-ly 150 \
  --source-label edsm-one-public-system \
  --output-dir /path/to/measured-sources/edsm-demo
```

The EDSM sample yields one system and 31 bodies at distance zero from the saved reference. EDSM body identity must match the paired public coordinate response. Public coordinates are not synthesized from private journals. `--center-file` can also read a saved `/v1/commander/context` response, using its confirmed `star_pos_ly`; the extraction center freezes at invocation and does not move during the scan. Missing confirmed position fails rather than falling back to zero or a target.

The two schemas are mapped independently in `edd-sources`. This prototype uses one adapter crate with separate source entry points; splitting provider crates later does not change transport or observation contracts.

## Output and meaning

- `systems.jsonl`: normalized selected systems, distances, body parent chains, landability, material percentages and source observation times where supplied. IDs are decimal strings; unknown properties remain null, distinct from a supplied empty list/map.
- `manifest.json`: input/output SHA-256, compressed input byte count, center digest/coordinates, radius, scan/selection/unlocated counts, time and resource limits.

A verified EOF is required before publication. Gzip framing/trailer/checksum, JSON array separators and trailing content are checked. Ordinary failures attempt removal of owned temporary staging, while retaining the resource reservation for operator recovery. An uncertain post-publication failure may leave the published directory and keeps that commitment. Existing output directories are never intentionally overwritten. This extractor has no resumable checkpoints; an interrupted ordinary gzip scan restarts from the beginning.

`source_scan_complete=true` means the supplied artifact was fully consumed. `coverage.status=partial` remains explicit: the prototype does not prove geographic completeness, resolve conflicts across providers, or equate an empty result with absence in the game. In particular, the acquired prefix and one-system API sample do not constitute a complete 150 ly catalog. Material percentage is ordinary composition, not farming-site confirmation or yield.

## Bounds and current limitations

The Spansh parser reads one JSON-array object at a time, with a 16 MiB source-record cap by default. It supports arbitrary read chunk boundaries, nested arrays/objects, escaped strings and unsigned IDs. It does not assume one record per line. Normalization memory is proportional to one bounded record, not the dump size; the byte cap is not an exact heap allocation cap. The guarded CLI defaults to a 64 MiB resource reservation and clamps output to that budget, including metadata checks. The pure library and explicit unmeasured-development path retain the historical 128 MiB output default. EDSM's one-system wrapper and its coordinate metadata are separately size-bounded.

Raise caps deliberately for measured workloads. Every outside-radius record still has to be read, and this initial adapter normalizes its fields before selection. Malformed records or unsupported field types fail the run rather than being silently skipped or quarantined into a completed catalog. There are no automatic provider calls, source-region seeking, canonical DB identity merges, deduplication across source records, body-parent FK resolution, fully curated material alias registry, or global retention policies yet.

The complete full Spansh dump was not downloaded or scanned. A populated-only dump or rolling time slice is not an equivalent baseline for all bodies in a region. Acquisition leases last at most 300 seconds and have no renewal path: hours-long broad scans and resumable staging remain unfinished work.

## Verification

```sh
cargo test -p edd-sources -p edd-importer
cargo clippy --workspace --all-targets -- -D warnings
```

Tests cover small read chunks, JSON escaping/framing, exact-radius inclusion, outside-radius exclusion, negative coordinates, unlocated systems, ID64 precision, optional/empty materials, source identity mismatch, output limits and truncated gzip. Real acquired sample runs are recorded under `.eddington/extracts/spansh-prefix-150ly` and `.eddington/extracts/edsm-center-150ly` on the development laptop; inputs/provenance are described in [SOURCE-SAMPLE.md](SOURCE-SAMPLE.md).

## Operational selection metadata stays private

An extract's full manifest can include a selection center derived from private
commander context, along with input hashes, labels and preparation metadata.
Treat those archives as private operational files. New Unix publication
packages use owner-only directories; existing archives are not automatically
repermissioned. The catalog stores a whitelisted public projection enforced by
migration 0011, and source search output excludes selection geometry/labels.
Complete original manifests stay in ingestion's private source registry and
operator archives; public source hashes and observation identities are retained.
