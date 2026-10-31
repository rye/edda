# Public source adapter boundary

Status: initial bounded sample adapters implemented in `edda-sources`; separate provider entry points share framing and normalization helpers. Provider-specific crate splitting remains optional.

## Ownership

Adapters translate a specific provider artifact/schema into typed public observations. Own format framing, provider keys, field meaning, unit conversion and schema-drift diagnostics. They do not decide geographic admission, source precedence, retention, SQL layout, private telemetry promotion or worker scheduling.

Ingestion supplies a bounded byte reader and immutable artifact context. The adapter yields system identity/position plus selected body/material observations under backpressure. An adapter can receive a field-selection request but cannot claim skipped fields are observed absent. No full-galaxy `Vec`, unbounded record allocation, or hidden provider call is permitted.

## Source capabilities

The initial adapters cover the Spansh system JSON array and EDSM paired system/body responses; see [prototype limits](../../docs/REGIONAL-EXTRACTOR.md). The full contract below remains a design target.

Each adapter declares supported artifact family, framing, compression, schema revision, identity quality, field availability, observation-time semantics, baseline versus rolling-window semantics and any documented deletion/completeness guarantees. Availability of a current upstream artifact is discovered by ingestion; this specification does not reverify historical upstream URLs or sizes.

The inherited Spansh design assumes a gzip-compressed top-level JSON array consumed one system at a time. Verify that framing against pinned fixtures before implementation. It is not NDJSON and provides no assumed geographic seeking. EDSM coordinate baseline and rolling body updates are distinct capabilities; a seven-day body window cannot establish a full initial body catalog.

## Failure contract

Emit structured `unsupported_schema`, `invalid_record`, `oversized_record`, `truncated_stream` and I/O failures with safe source location/digest. Quarantine recoverable complete records only when framing remains trustworthy. Corrupted JSON-array framing aborts the stream; never guess a next object boundary and call the run complete. Quarantines affect coverage claims.

Configure per-record, decompression-buffer and output-batch limits. Backpressure stops parsing ahead of staging capacity. Retain unknown fields only within explicit bounded diagnostics policy. Full raw provider documents are not required permanent database storage.

## Verification and deferred work

Fixtures cover gzip chunk boundaries, nested objects, truncated arrays, unknown fields, oversized systems, unsigned IDs, missing versus empty fields and mixed-case materials. Random geographic record order must not change selected results. Provider-specific terms and attribution are recorded with artifacts before redistribution. EDDN and narrowly scoped remote enrichment APIs are future adapters, not assumed source availability.
