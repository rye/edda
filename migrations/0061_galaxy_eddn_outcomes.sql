-- Per-kind outcome totals, retained message counts and spool usage of each EDDN
-- worker, replaced whole at every status publication. The table holds one row
-- per worker, so validating the constraint reads only those rows.
ALTER TABLE edda_galaxy.eddn_worker_status
	ADD COLUMN outcomes jsonb
		CONSTRAINT eddn_worker_status_outcomes_check CHECK (
			outcomes IS NULL
			OR (jsonb_typeof(outcomes) = 'object' AND octet_length(outcomes::text) <= 65536)
		);
