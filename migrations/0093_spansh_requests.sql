-- Owner: edd-galaxy. The dashboard's requests for a Spansh dump, one row for each kind.
-- The table exists already where an operator created it before this migration.
CREATE TABLE IF NOT EXISTS edda_galaxy.spansh_request (
	tier text PRIMARY KEY CHECK (tier IN ('day', 'week')),
	requested_at timestamptz,
	started_at timestamptz,
	outcome text CHECK (outcome IN ('running','completed','unchanged','failed','interrupted'))
);
REVOKE ALL ON edda_galaxy.spansh_request FROM PUBLIC;
INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('day'), ('week') ON CONFLICT DO NOTHING;

ALTER TABLE edda_galaxy.migration
	-- Programs from before a breaking migration refuse the schema after it.
	ADD COLUMN is_breaking boolean NOT NULL DEFAULT false;
