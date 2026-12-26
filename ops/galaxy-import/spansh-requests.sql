-- Optional. Run once as the maintenance owner, only on an operator installation.
-- This creates no roles and grants no dashboard access.
--
-- A maintenance worker that logs in as another role than the owner needs both of these,
-- because it reads the rows that it changes:
--   GRANT SELECT, UPDATE ON edda_galaxy.spansh_request TO <worker role>;
-- Without them it keeps its schedule and takes no requests. A running worker looks for
-- the table and its privileges again every minute, so it needs no restart.
BEGIN;
CREATE TABLE edda_galaxy.spansh_request (
	tier text PRIMARY KEY CHECK (tier IN ('day', 'week')),
	requested_at timestamptz,
	started_at timestamptz,
	outcome text CHECK (outcome IN ('running','completed','unchanged','failed','interrupted'))
);
REVOKE ALL ON edda_galaxy.spansh_request FROM PUBLIC;
INSERT INTO edda_galaxy.spansh_request (tier) VALUES ('day'), ('week');
COMMIT;
