-- Minimal legacy projection fixture, not a migration/audit substitute. Production
-- installs/verifies historical migrations before the additive V1 contract SQL.
CREATE SCHEMA edda_galaxy;
CREATE TABLE edda_galaxy.entity (
	world text NOT NULL,kind text NOT NULL,key text NOT NULL,
	data jsonb NOT NULL,provenance jsonb NOT NULL,
	PRIMARY KEY(world,kind,key)
);
INSERT INTO edda_galaxy.entity VALUES('live','station','4374738435',
	'{"name":"Synthetic Port","market":{"commodities":{"gold":{"stock":5}}}}',
	'{"v":[],"x":{}}');
