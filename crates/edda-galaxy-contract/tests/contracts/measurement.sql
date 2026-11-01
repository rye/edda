-- Prototype physical measurement only. Not a registered migration or approved
-- final market schema. Run exclusively inside an owned disposable fixture.
CREATE EXTENSION cube WITH SCHEMA public;
CREATE SCHEMA contract_measurement;
REVOKE ALL ON SCHEMA contract_measurement FROM PUBLIC;
CREATE DOMAIN contract_measurement.game_id AS text
	CHECK (VALUE ~ '^(0|[1-9][0-9]{0,19})$'
		AND (length(VALUE) < 20 OR VALUE COLLATE "C" <= '18446744073709551615' COLLATE "C"));
CREATE DOMAIN contract_measurement.world AS text
	CHECK (VALUE IN ('live', 'legacy', 'unknown'));
CREATE TABLE contract_measurement.directory (
	world contract_measurement.world NOT NULL,
	address contract_measurement.game_id NOT NULL,
	name text NOT NULL CHECK (name <> ''),
	x double precision NOT NULL CHECK (x BETWEEN -10000000 AND 10000000),
	y double precision NOT NULL CHECK (y BETWEEN -10000000 AND 10000000),
	z double precision NOT NULL CHECK (z BETWEEN -10000000 AND 10000000),
	PRIMARY KEY(world,address)
);
CREATE INDEX directory_name ON contract_measurement.directory(world,name);
CREATE INDEX directory_xyz ON contract_measurement.directory USING gist(public.cube(ARRAY[x,y,z]));

-- Stable market identity and historical location. Scope is explicitly included
-- only for measurement; this prototype supplies NO public-reader grant or RLS
-- design and must not be used for authorized application resolution.
CREATE TABLE contract_measurement.market_identity (
	visibility_scope text NOT NULL,
	world contract_measurement.world NOT NULL,
	market_id contract_measurement.game_id NOT NULL,
	PRIMARY KEY(visibility_scope,world,market_id)
);
CREATE TABLE contract_measurement.market_observation (
	visibility_scope text NOT NULL,
	world contract_measurement.world NOT NULL,
	market_id contract_measurement.game_id NOT NULL,
	digest text NOT NULL,
	observed_at timestamptz NOT NULL,
	system_address contract_measurement.game_id NOT NULL,
	payload jsonb NOT NULL,
	PRIMARY KEY(visibility_scope,world,market_id,digest),
	FOREIGN KEY(visibility_scope,world,market_id) REFERENCES contract_measurement.market_identity
);
ALTER TABLE contract_measurement.market_observation ALTER COLUMN payload SET COMPRESSION lz4;
ALTER TABLE contract_measurement.market_observation ALTER COLUMN payload SET STORAGE EXTENDED;
CREATE INDEX observation_age ON contract_measurement.market_observation(observed_at);
CREATE INDEX observation_commodity_keys ON contract_measurement.market_observation
	USING gin (jsonb_path_query_array(payload, '$.commodities[*].symbol'::jsonpath));
CREATE TABLE contract_measurement.market_support (
	visibility_scope text NOT NULL,
	world contract_measurement.world NOT NULL,
	market_id contract_measurement.game_id NOT NULL,
	digest text NOT NULL,
	source_digest text NOT NULL,
	provenance jsonb NOT NULL,
	PRIMARY KEY(visibility_scope,world,market_id,digest,source_digest),
	FOREIGN KEY(visibility_scope,world,market_id,digest) REFERENCES contract_measurement.market_observation ON DELETE CASCADE
);
-- Projection/ordering records can outlive evicted payloads. Application rules
-- and expiry/size bounds are NOT implemented by this measurement fixture.
CREATE TABLE contract_measurement.market_current (
	visibility_scope text NOT NULL,
	world contract_measurement.world NOT NULL,
	market_id contract_measurement.game_id NOT NULL,
	digest text NOT NULL,
	observed_at timestamptz NOT NULL,
	availability text NOT NULL,
	coverage jsonb NOT NULL,
	PRIMARY KEY(visibility_scope,world,market_id),
	FOREIGN KEY(visibility_scope,world,market_id) REFERENCES contract_measurement.market_identity
);
CREATE INDEX current_age ON contract_measurement.market_current(observed_at);
CREATE TABLE contract_measurement.market_access (
	visibility_scope text NOT NULL,
	world contract_measurement.world NOT NULL,
	market_id contract_measurement.game_id NOT NULL,
	last_access timestamptz NOT NULL,
	PRIMARY KEY(visibility_scope,world,market_id),
	FOREIGN KEY(visibility_scope,world,market_id) REFERENCES contract_measurement.market_identity
);
CREATE INDEX access_lru ON contract_measurement.market_access(last_access,visibility_scope,world,market_id);
CREATE TABLE contract_measurement.market_staging (
	visibility_scope text NOT NULL,
	world contract_measurement.world NOT NULL,
	market_id contract_measurement.game_id NOT NULL,
	payload jsonb NOT NULL
);
ALTER TABLE contract_measurement.market_staging ALTER COLUMN payload SET COMPRESSION lz4;
ALTER TABLE contract_measurement.market_staging ALTER COLUMN payload SET STORAGE EXTENDED;
REVOKE ALL ON ALL TABLES IN SCHEMA contract_measurement FROM PUBLIC;
