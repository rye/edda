ALTER TABLE edda_galaxy.baseline_system
	ADD COLUMN source_digest bytea,
	ADD COLUMN source_batch text[];
