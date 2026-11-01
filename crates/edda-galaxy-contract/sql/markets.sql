-- One market lifecycle. No uploader/commander/visibility/pool discriminator.
CREATE SCHEMA edda_market;
REVOKE ALL ON SCHEMA edda_market FROM PUBLIC;
CREATE DOMAIN edda_market.instant AS text CHECK (
	VALUE COLLATE "C" ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}\.[0-9]{9}Z$'
);
CREATE TABLE edda_market.control (
	singleton boolean PRIMARY KEY CHECK(singleton),
	budget_bytes bigint NOT NULL CHECK(budget_bytes=1073741824),
	clock_high_water edda_market.instant NOT NULL,
	head_count bigint NOT NULL DEFAULT 0 CHECK(head_count BETWEEN 0 AND 1000000)
);
CREATE FUNCTION edda_market.check_clock_advance() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
	IF NEW.clock_high_water COLLATE "C" < OLD.clock_high_water COLLATE "C" THEN
		RAISE EXCEPTION 'market retention clock cannot move backwards';
	END IF;
	RETURN NEW;
END $$;
CREATE TRIGGER market_clock_advance BEFORE UPDATE OF clock_high_water ON edda_market.control
	FOR EACH ROW EXECUTE FUNCTION edda_market.check_clock_advance();
CREATE TABLE edda_market.identity (
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	PRIMARY KEY(world,market_id)
);
CREATE TABLE edda_market.observation (
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	kind text NOT NULL CHECK(kind IN ('commodity','shipyard','outfitting')),
	observed_at edda_market.instant NOT NULL,
	digest bytea NOT NULL CHECK(octet_length(digest)=32),
	system_address edda_galaxy_v1.game_id NOT NULL,
	station_name text,
	payload jsonb NOT NULL,
	canonical_bytes integer NOT NULL CHECK(canonical_bytes BETWEEN 1 AND 2097152),
	support jsonb NOT NULL,
	PRIMARY KEY(world,market_id,kind,observed_at,digest),
	FOREIGN KEY(world,market_id) REFERENCES edda_market.identity,
	FOREIGN KEY(world,system_address) REFERENCES edda_galaxy_v1.system_index DEFERRABLE INITIALLY DEFERRED
);
ALTER TABLE edda_market.observation ALTER COLUMN payload SET COMPRESSION lz4;
ALTER TABLE edda_market.observation ALTER COLUMN payload SET STORAGE EXTENDED;
CREATE INDEX observation_age ON edda_market.observation(observed_at COLLATE "C");
CREATE INDEX observation_commodity_keys ON edda_market.observation USING gin
	(jsonb_path_query_array(payload,'$.commodities.keyvalue().key'::jsonpath)) WHERE kind='commodity';
CREATE TABLE edda_market.head (
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	kind text NOT NULL CHECK(kind IN ('commodity','shipyard','outfitting')),
	observed_at edda_market.instant NOT NULL,
	digest bytea NOT NULL CHECK(octet_length(digest)=32),
	payload_time edda_market.instant,
	payload_digest bytea,
	gap_first edda_market.instant,
	gap_last edda_market.instant,
	PRIMARY KEY(world,market_id,kind),
	FOREIGN KEY(world,market_id) REFERENCES edda_market.identity,
	FOREIGN KEY(world,market_id,kind,payload_time,payload_digest)
		REFERENCES edda_market.observation DEFERRABLE INITIALLY DEFERRED,
	CHECK((payload_time IS NULL)=(payload_digest IS NULL)),
	CHECK(payload_time IS NULL OR (payload_time=observed_at AND payload_digest=digest)),
	CHECK((gap_first IS NULL)=(gap_last IS NULL)),
	CHECK(gap_first IS NULL OR gap_first COLLATE "C" <= gap_last COLLATE "C")
);
CREATE INDEX head_age ON edda_market.head(observed_at COLLATE "C");
CREATE FUNCTION edda_market.count_heads() RETURNS trigger
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
BEGIN
	UPDATE edda_market.control SET head_count=head_count+CASE WHEN TG_OP='INSERT' THEN 1 ELSE -1 END WHERE singleton;
	IF NOT FOUND THEN RAISE EXCEPTION 'market lifecycle control not initialized'; END IF;
	RETURN NULL;
END $$;
CREATE TRIGGER market_head_count AFTER INSERT OR DELETE ON edda_market.head
	FOR EACH ROW EXECUTE FUNCTION edda_market.count_heads();
CREATE TABLE edda_market.position (
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	system_address edda_galaxy_v1.game_id NOT NULL,
	observed_at edda_market.instant,
	digest bytea NOT NULL CHECK(octet_length(digest)=32),
	support jsonb NOT NULL,
	PRIMARY KEY(world,market_id),
	FOREIGN KEY(world,market_id) REFERENCES edda_market.identity,
	FOREIGN KEY(world,system_address) REFERENCES edda_galaxy_v1.system_index DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE edda_market.access (
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	last_access edda_market.instant NOT NULL,
	PRIMARY KEY(world,market_id),
	FOREIGN KEY(world,market_id) REFERENCES edda_market.identity
);
CREATE INDEX access_lru ON edda_market.access(last_access COLLATE "C",world,market_id);
CREATE TABLE edda_market.station_context (
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	name jsonb,
	station_type jsonb,
	carrier_docking_access jsonb,
	PRIMARY KEY(world,market_id),
	FOREIGN KEY(world,market_id) REFERENCES edda_market.identity
);
-- Each new observation can transiently exist in its transaction's replacement
-- rows. No permanent duplicated staging payload is needed by this schema.
-- File inbox/latest/history and backups are nevertheless charged to the budget.
CREATE TABLE edda_market.receipt (
	source_digest bytea NOT NULL CHECK(octet_length(source_digest)=32),
	world edda_galaxy_v1.world NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	kind text NOT NULL CHECK(kind IN ('commodity','shipyard','outfitting')),
	observed_at edda_market.instant NOT NULL,
	observation_digest bytea NOT NULL CHECK(octet_length(observation_digest)=32),
	captured_at edda_market.instant,
	received_at edda_market.instant,
	PRIMARY KEY(source_digest,world,market_id,kind,observed_at,observation_digest),
	FOREIGN KEY(world,market_id,kind,observed_at,observation_digest)
		REFERENCES edda_market.observation ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
);
CREATE FUNCTION edda_market.effective_now() RETURNS text LANGUAGE sql STABLE
SET search_path=pg_catalog,public AS $$
	SELECT greatest(clock_high_water COLLATE "C",
		(to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US')||'000Z') COLLATE "C")
	FROM edda_market.control WHERE singleton
$$;
CREATE FUNCTION edda_market.age_cutoff() RETURNS text LANGUAGE sql STABLE
SET search_path=pg_catalog,public AS $$
	WITH clock AS (SELECT edda_market.effective_now() AS t)
	SELECT to_char(((left(t,19)||'Z')::timestamptz AT TIME ZONE 'UTC')-interval '30 days','YYYY-MM-DD"T"HH24:MI:SS')||substring(t FROM 20) FROM clock
$$;
CREATE VIEW edda_market.retained_history WITH (security_barrier=true) AS
	SELECT * FROM edda_market.observation
	WHERE observed_at COLLATE "C">edda_market.age_cutoff() COLLATE "C"
		AND observed_at COLLATE "C"<=edda_market.effective_now() COLLATE "C";
-- A single semantic current view: history is never searched for fallback stock.
CREATE VIEW edda_market.current WITH (security_barrier=true) AS
	SELECT h.world,h.market_id,h.kind,h.observed_at,h.digest,o.system_address,
		o.station_name,o.payload,o.support,s.station_type,s.carrier_docking_access
	FROM edda_market.head h JOIN edda_market.retained_history o
		ON (o.world,o.market_id,o.kind,o.observed_at,o.digest)=
			(h.world,h.market_id,h.kind,h.payload_time,h.payload_digest)
	JOIN edda_market.position p ON (p.world,p.market_id)=(h.world,h.market_id)
	LEFT JOIN edda_market.station_context s ON (s.world,s.market_id)=(h.world,h.market_id)
	WHERE o.system_address=p.system_address
		AND (p.observed_at IS NULL OR h.observed_at COLLATE "C">=p.observed_at COLLATE "C");
REVOKE ALL ON ALL TABLES IN SCHEMA edda_market FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_market FROM PUBLIC;
