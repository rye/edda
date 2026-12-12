CREATE TABLE edda_galaxy.spansh_coverage (
	scope_hash text NOT NULL,
	kind text NOT NULL CHECK (kind IN ('full', 'day', 'week', 'month', 'legacy')),
	source_url text NOT NULL,
	etag text NOT NULL,
	artifact text NOT NULL,
	cutoff timestamptz NOT NULL,
	observed_data_cutoff timestamptz,
	complete boolean NOT NULL,
	PRIMARY KEY (scope_hash, kind, source_url, etag)
);
