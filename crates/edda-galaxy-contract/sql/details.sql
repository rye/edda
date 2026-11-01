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
