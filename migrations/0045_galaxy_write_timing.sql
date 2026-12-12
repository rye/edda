CREATE TABLE edda_galaxy.write_timing (
	window_start timestamptz NOT NULL,
	window_end timestamptz NOT NULL CHECK (window_end = window_start + interval '60 seconds'),
	process text NOT NULL CHECK (octet_length(process) BETWEEN 1 AND 128),
	root text NOT NULL CHECK (octet_length(root) BETWEEN 1 AND 4096),
	source_kind text NOT NULL CHECK (source_kind IN ('eddn', 'import')),
	phase text NOT NULL CHECK (octet_length(phase) BETWEEN 1 AND 32),
	count bigint NOT NULL CHECK (count > 0),
	rows bigint NOT NULL CHECK (rows >= 0),
	total_micros bigint NOT NULL CHECK (total_micros >= 0),
	max_micros bigint NOT NULL CHECK (max_micros >= 0),
	p50_micros bigint NOT NULL CHECK (p50_micros BETWEEN 0 AND max_micros),
	p95_micros bigint NOT NULL CHECK (p95_micros BETWEEN p50_micros AND max_micros),
	errors bigint NOT NULL CHECK (errors BETWEEN 0 AND count),
	histogram bigint[] NOT NULL CHECK (
		array_ndims(histogram) = 1 AND array_lower(histogram, 1) = 1
		AND cardinality(histogram) = 32 AND array_position(histogram, NULL) IS NULL
		AND 0 <= ALL(histogram)
	),
	PRIMARY KEY (window_start, process, source_kind, phase)
);

CREATE INDEX galaxy_write_timing_window_end ON edda_galaxy.write_timing (window_end DESC);

REVOKE ALL ON edda_galaxy.write_timing FROM PUBLIC;
