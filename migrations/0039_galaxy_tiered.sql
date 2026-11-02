-- Tiered V1 additive installation. Explicit operator migration only.
-- Frozen executable DDL from the independently reviewed contract; do not edit
-- historical migrations. Data conversion and application activation are separate.
CREATE EXTENSION IF NOT EXISTS cube WITH SCHEMA public;
-- Executable V1 detail-storage contract. Not registered as a live migration.
-- The integrator owns registration, grants, conversion and cutover separately.
CREATE SCHEMA edda_galaxy_v1;
REVOKE ALL ON SCHEMA edda_galaxy_v1 FROM PUBLIC;
-- The old EDDN overlay stays authoritative for its non-market fields. Query
-- roles do not need raw legacy market projection access after common-store cutover.
CREATE VIEW edda_galaxy_v1.legacy_overlay WITH (security_barrier=true) AS
	SELECT world,kind,key,data-'market' AS data,
		jsonb_build_object('v',provenance->'v','x',(provenance->'x')-'market') AS provenance
	FROM edda_galaxy.entity;
CREATE DOMAIN edda_galaxy_v1.world AS text CHECK (VALUE IN ('live','legacy','unknown'));
CREATE DOMAIN edda_galaxy_v1.game_id AS text CHECK (
	VALUE ~ '^(0|[1-9][0-9]{0,19})$' AND
	(length(VALUE)<20 OR VALUE COLLATE "C" <= '18446744073709551615' COLLATE "C")
);
CREATE TABLE edda_galaxy_v1.migration (
	version integer PRIMARY KEY,
	checksum text NOT NULL CHECK(checksum ~ '^[0-9a-f]{64}$'),
	shape jsonb NOT NULL
);
CREATE TABLE edda_galaxy_v1.import_run (
	binding_hash bytea PRIMARY KEY CHECK(octet_length(binding_hash)=32),
	binding jsonb NOT NULL,
	progress jsonb NOT NULL,
	last_ordinal bigint NOT NULL CHECK(last_ordinal>=0),
	parser_eof boolean NOT NULL DEFAULT false,
	decompressor_eof boolean NOT NULL DEFAULT false,
	complete boolean NOT NULL DEFAULT false
);
-- These tables contain rebuildable accounting, never canonical authority.
CREATE UNLOGGED TABLE edda_galaxy_v1.import_seen (
	address_bits bigint PRIMARY KEY,
	first_ordinal bigint NOT NULL CHECK(first_ordinal>0),
	first_selected_ordinal bigint CHECK(first_selected_ordinal>=first_ordinal)
);
CREATE UNLOGGED TABLE edda_galaxy_v1.import_seen_lease (
	singleton boolean PRIMARY KEY CHECK(singleton),
	binding_hash bytea NOT NULL CHECK(octet_length(binding_hash)=32),
	world edda_galaxy_v1.world NOT NULL
);
CREATE TABLE edda_galaxy_v1.system_index (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	name text NOT NULL CHECK (name<>''),
	x double precision NOT NULL CHECK (x BETWEEN -10000000 AND 10000000),
	y double precision NOT NULL CHECK (y BETWEEN -10000000 AND 10000000),
	z double precision NOT NULL CHECK (z BETWEEN -10000000 AND 10000000),
	PRIMARY KEY(world,address)
);
CREATE INDEX system_index_name ON edda_galaxy_v1.system_index(world,lower(name));
-- Reuses cube GiST, with nonzero-volume index keys. Exact XYZ filtering remains
-- mandatory; padding changes candidate bounds, never the stored coordinates.
CREATE INDEX system_index_xyz ON edda_galaxy_v1.system_index USING gist
	(public.cube_enlarge(public.cube(ARRAY[x,y,z]),0.0009765625,3));
-- Shared source/schema/artifact descriptors avoid repeating long source strings
-- in every dump-wide directory row. No source-driven mapping engine exists.
CREATE TABLE edda_galaxy_v1.source_descriptor (
	id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
	descriptor_hash bytea NOT NULL UNIQUE CHECK(octet_length(descriptor_hash)=32),
	source text NOT NULL,
	source_schema text NOT NULL,
	transformation text NOT NULL,
	artifact_sha256 bytea CHECK(artifact_sha256 IS NULL OR octet_length(artifact_sha256)=32),
	record_digest_scope text NOT NULL CHECK(record_digest_scope IN ('raw_record_bytes','canonical_source_json','legacy_observation'))
);
CREATE TABLE edda_galaxy_v1.directory_evidence (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	base_source integer NOT NULL REFERENCES edda_galaxy_v1.source_descriptor,
	base_record_sha256 bytea NOT NULL CHECK(octet_length(base_record_sha256)=32),
	base_observed_seconds bigint,
	base_observed_nanos integer CHECK(base_observed_nanos BETWEEN 0 AND 999999999),
	base_original_timestamp text,
	exceptions jsonb NOT NULL DEFAULT '{}',
	source_coordinates jsonb,
	CHECK((base_observed_seconds IS NULL)=(base_observed_nanos IS NULL)),
	PRIMARY KEY(world,address),
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.system_index
);
CREATE TABLE edda_galaxy_v1.conversion_progress (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	legacy_chunk text NOT NULL,
	legacy_ordinal integer NOT NULL CHECK(legacy_ordinal>=0),
	PRIMARY KEY(world,address),
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.system_index
);
CREATE TABLE edda_galaxy_v1.system_metadata (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	primary_star_class jsonb,
	primary_star_class_ambiguous boolean NOT NULL,
	population jsonb,
	allegiance jsonb,
	government jsonb,
	extensions jsonb NOT NULL,
	CHECK(NOT primary_star_class_ambiguous OR primary_star_class IS NULL),
	PRIMARY KEY(world,address),
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.system_index
);
CREATE TABLE edda_galaxy_v1.chunk (
	world edda_galaxy_v1.world NOT NULL,
	cell bytea NOT NULL CHECK (octet_length(cell)=20),
	address text NOT NULL,
	depth smallint NOT NULL CHECK(depth BETWEEN 0 AND 20),
	bounds public.cube NOT NULL CHECK (public.cube_dim(bounds)=3),
	state text NOT NULL CHECK(state IN ('packed','unpacked','internal')),
	members integer NOT NULL CHECK(members>=0),
	payload jsonb,
	canonical_bytes integer NOT NULL CHECK(canonical_bytes BETWEEN 0 AND 67108864),
	PRIMARY KEY(world,cell),
	CHECK((state='packed' AND payload IS NOT NULL AND canonical_bytes>0 AND members>0)
		OR (state='unpacked' AND payload IS NULL AND canonical_bytes=0 AND members>0)
		OR (state='internal' AND payload IS NULL AND canonical_bytes=0 AND members=0))
);
ALTER TABLE edda_galaxy_v1.chunk ALTER COLUMN payload SET COMPRESSION lz4;
ALTER TABLE edda_galaxy_v1.chunk ALTER COLUMN payload SET STORAGE EXTENDED;
CREATE TABLE edda_galaxy_v1.membership (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	cell bytea NOT NULL,
	PRIMARY KEY(world,address),
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.system_index DEFERRABLE INITIALLY DEFERRED,
	FOREIGN KEY(world,cell) REFERENCES edda_galaxy_v1.chunk DEFERRABLE INITIALLY DEFERRED,
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.system_metadata DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX membership_cell ON edda_galaxy_v1.membership(world,cell,address);
CREATE TABLE edda_galaxy_v1.system_detail (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	body_count integer NOT NULL CHECK(body_count>=0),
	station_count integer NOT NULL CHECK(station_count>=0),
	PRIMARY KEY(world,address),
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.membership DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE edda_galaxy_v1.body_detail (
	world edda_galaxy_v1.world NOT NULL,
	system_address edda_galaxy_v1.game_id NOT NULL,
	identity_kind text NOT NULL CHECK(identity_kind IN ('game_body_id','body_address')),
	identity_id edda_galaxy_v1.game_id NOT NULL,
	identity_support jsonb NOT NULL,
	body_address edda_galaxy_v1.game_id,
	name jsonb, body_type jsonb, sub_type jsonb, main_star jsonb,
	spectral_class jsonb, landable jsonb, temperature_k jsonb,
	materials_percent jsonb, parents jsonb, extensions jsonb NOT NULL,
	PRIMARY KEY(world,system_address,identity_kind,identity_id),
	UNIQUE(world,system_address,body_address),
	CHECK(identity_kind<>'body_address' OR body_address IS NOT DISTINCT FROM identity_id),
	FOREIGN KEY(world,system_address) REFERENCES edda_galaxy_v1.system_detail ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED
);
CREATE TABLE edda_galaxy_v1.station_detail (
	world edda_galaxy_v1.world NOT NULL,
	system_address edda_galaxy_v1.game_id NOT NULL,
	market_id edda_galaxy_v1.game_id NOT NULL,
	identity_support jsonb NOT NULL,
	parent_kind text,
	parent_id edda_galaxy_v1.game_id,
	parent_stamp jsonb,
	name jsonb, station_type jsonb, carrier_docking_access jsonb,
	services jsonb, extensions jsonb NOT NULL,
	PRIMARY KEY(world,system_address,market_id),
	CHECK((parent_kind IS NULL)=(parent_id IS NULL)),
	CHECK((parent_kind IS NULL)=(parent_stamp IS NULL)),
	FOREIGN KEY(world,system_address) REFERENCES edda_galaxy_v1.system_detail ON DELETE CASCADE DEFERRABLE INITIALLY DEFERRED,
	FOREIGN KEY(world,system_address,parent_kind,parent_id) REFERENCES edda_galaxy_v1.body_detail DEFERRABLE INITIALLY DEFERRED
);

-- Called by the owned transaction's commit path for every dirty chunk. Domain
-- validation and canonical digests are additionally checked in Rust. Database
-- owner/admin direct writes are outside that application API's guarantees.
CREATE FUNCTION edda_galaxy_v1.assert_chunk(w text,c bytea) RETURNS void
LANGUAGE plpgsql SET search_path=pg_catalog,public AS $$
DECLARE ch edda_galaxy_v1.chunk%ROWTYPE; n bigint; row_record record;
BEGIN
	SELECT * INTO ch FROM edda_galaxy_v1.chunk WHERE world=w AND cell=c;
	IF NOT FOUND THEN
		IF EXISTS(SELECT 1 FROM edda_galaxy_v1.membership WHERE world=w AND cell=c) THEN
			RAISE EXCEPTION 'missing authoritative chunk';
		END IF;
		RETURN;
	END IF;
	SELECT count(*) INTO n FROM edda_galaxy_v1.membership WHERE world=w AND cell=c;
	IF n<>ch.members THEN RAISE EXCEPTION 'chunk member count mismatch'; END IF;
	IF ch.state='packed' THEN
		IF EXISTS(SELECT 1 FROM edda_galaxy_v1.system_detail d JOIN edda_galaxy_v1.membership m USING(world,address) WHERE m.world=w AND m.cell=c) THEN
			RAISE EXCEPTION 'two authoritative detail representations';
		END IF;
		IF jsonb_typeof(ch.payload->'systems') IS DISTINCT FROM 'array'
			OR jsonb_array_length(ch.payload->'systems')<>ch.members THEN
			RAISE EXCEPTION 'packed member count mismatch';
		END IF;
		IF EXISTS(SELECT 1 FROM jsonb_array_elements(ch.payload->'systems') s
			WHERE s->'key'->>'world' IS DISTINCT FROM w OR NOT EXISTS(
				SELECT 1 FROM edda_galaxy_v1.membership m WHERE m.world=w AND m.cell=c AND m.address=s->'key'->>'address'))
			OR (SELECT count(DISTINCT s->'key'->>'address') FROM jsonb_array_elements(ch.payload->'systems') s)<>ch.members THEN
			RAISE EXCEPTION 'packed membership mismatch';
		END IF;
	ELSIF ch.state='unpacked' THEN
		FOR row_record IN SELECT m.address,d.body_count,d.station_count FROM edda_galaxy_v1.membership m
			LEFT JOIN edda_galaxy_v1.system_detail d USING(world,address) WHERE m.world=w AND m.cell=c LOOP
			IF row_record.body_count IS NULL OR row_record.station_count IS NULL
				OR row_record.body_count<>(SELECT count(*) FROM edda_galaxy_v1.body_detail WHERE world=w AND system_address=row_record.address)
				OR row_record.station_count<>(SELECT count(*) FROM edda_galaxy_v1.station_detail WHERE world=w AND system_address=row_record.address) THEN
				RAISE EXCEPTION 'incomplete unpacked detail representation';
			END IF;
		END LOOP;
	END IF;
END $$;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_galaxy_v1 FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_galaxy_v1 FROM PUBLIC;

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
		s.name->>'value' AS station_name,o.payload,o.support,s.station_type,s.carrier_docking_access
	FROM edda_market.head h JOIN edda_market.retained_history o
		ON (o.world,o.market_id,o.kind,o.observed_at,o.digest)=
			(h.world,h.market_id,h.kind,h.payload_time,h.payload_digest)
	JOIN edda_market.position p ON (p.world,p.market_id)=(h.world,h.market_id)
	LEFT JOIN edda_market.station_context s ON (s.world,s.market_id)=(h.world,h.market_id)
	WHERE o.system_address=p.system_address
		AND (p.observed_at IS NULL OR h.observed_at COLLATE "C">=p.observed_at COLLATE "C");
REVOKE ALL ON ALL TABLES IN SCHEMA edda_market FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_market FROM PUBLIC;
