# Initial public source sample

Acquired for local sample-first development on 25 October 2026 UTC. Files live in ignored `.eddington/sources/`; they are not repository fixtures or a complete regional catalog. `sample-manifest.json` records URLs, retrieval time, checksums and scope.

## Downloaded data

- `spansh-galaxy-prefix.gz.part`: exactly the first 8 MiB of the upstream full `galaxy.json.gz`, downloaded with HTTP Range. The response was 206 with the expected Content-Range. This is an incomplete gzip stream and must not be passed off as a completed dump.
- `spansh-prefix-sample.json`: 256 complete system objects recovered from that prefix, framed as a valid JSON array. Their body trees remain present for parser development. No match to the commander's 150 ly radius was found in these 256 objects; that does not mean the region has no reported systems.
- `spansh-prefix-sample.json.gz`: a newly generated, complete gzip of the same valid array, for normal streaming-parser tests. This is a derived sample, not an upstream artifact.
- `edsm-center-system.json`: public identity and coordinates of the reference system. Coordinates match the privately observed journal location, but the public fixture gets its identity/position from EDSM rather than promoting a journal observation.
- `edsm-center-bodies.json`: the public EDSM response for that system: 31 reported bodies, including 23 landable bodies with material fields. This is one-system body coverage, not a surrounding-region scan.

The sources have different schemas: Spansh contains system objects with nested bodies in a top-level JSON array; EDSM's bodies endpoint returns a system response wrapper with a body list. Separate adapters must interpret them. Material presence does not imply harvesting-site confirmation or guaranteed yield.

## Observed upstream sizes

HEAD responses at acquisition time reported full Spansh dump 118,248,366,795 compressed bytes, populated-only 4,591,364,166 bytes and one-day update 1,259,227,703 bytes. Only the 8 MiB range and small EDSM responses were downloaded. These observations are not permanent size guarantees.

The full source is expensive to scan; populated-only excludes unpopulated systems and a one-day window excludes observations not updated in that window. Neither smaller artifact is an equivalent complete 150 ly body baseline. Choose full-source preparation or a documented bounded regional acquisition path explicitly after validating the adapters. Ordinary search must never schedule that full scan.

## References

- [Spansh downloads](https://www.spansh.co.uk/dumps)
- [Spansh published download schema](https://github.com/spansh/elite_dangerous_schemas/blob/main/galaxy.downloads.openapi.json)
- [EDSM systems API](https://www.edsm.net/en_GB/api-v1)
- [EDSM body sample endpoint](https://www.edsm.net/api-system-v1/bodies?systemName=12%20G.%20Canis%20Minoris)

The next implementation step is a bounded streaming reader and deterministic radius extraction with explicit incomplete-source coverage. A complete geographic sample is not established by this acquisition step.
