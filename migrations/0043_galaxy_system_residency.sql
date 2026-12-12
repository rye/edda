-- Registration of the additive system residency contract.
-- Add per-system authority to unpacked leaves. Existing chunks are unchanged.
CREATE TABLE edda_galaxy_v1.system_packed (
	world edda_galaxy_v1.world NOT NULL,
	address edda_galaxy_v1.game_id NOT NULL,
	-- The classifier returns None outside the named regions. Zero reserves
	-- an index bucket for such retained systems after coordinate corrections.
	region smallint NOT NULL CHECK(region BETWEEN 0 AND 42),
	payload jsonb NOT NULL,
	canonical_bytes integer NOT NULL CHECK(canonical_bytes BETWEEN 1 AND 67108864),
	PRIMARY KEY(world,address),
	FOREIGN KEY(world,address) REFERENCES edda_galaxy_v1.membership DEFERRABLE INITIALLY DEFERRED
);
ALTER TABLE edda_galaxy_v1.system_packed ALTER COLUMN payload SET COMPRESSION lz4;
ALTER TABLE edda_galaxy_v1.system_packed ALTER COLUMN payload SET STORAGE EXTENDED;
CREATE INDEX system_packed_region ON edda_galaxy_v1.system_packed(world,region);
REVOKE ALL ON edda_galaxy_v1.system_packed FROM PUBLIC;

CREATE OR REPLACE FUNCTION edda_galaxy_v1.assert_chunk(w text,c bytea) RETURNS void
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
		IF EXISTS(SELECT 1 FROM edda_galaxy_v1.system_detail d JOIN edda_galaxy_v1.membership m USING(world,address) WHERE m.world=w AND m.cell=c)
			OR EXISTS(SELECT 1 FROM edda_galaxy_v1.system_packed p JOIN edda_galaxy_v1.membership m USING(world,address) WHERE m.world=w AND m.cell=c) THEN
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
		FOR row_record IN SELECT m.address,d.body_count,d.station_count,p.payload
			FROM edda_galaxy_v1.membership m
			LEFT JOIN edda_galaxy_v1.system_detail d USING(world,address)
			LEFT JOIN edda_galaxy_v1.system_packed p USING(world,address)
			WHERE m.world=w AND m.cell=c LOOP
			IF (row_record.body_count IS NOT NULL) = (row_record.payload IS NOT NULL) THEN
				RAISE EXCEPTION 'expected exactly one authoritative system detail representation';
			END IF;
			IF row_record.payload IS NOT NULL THEN
				IF row_record.payload->>'contract' IS DISTINCT FROM 'edda-tiered-galaxy-v1-draft-4'
					OR jsonb_typeof(row_record.payload->'systems') IS DISTINCT FROM 'array' THEN
					RAISE EXCEPTION 'invalid system-packed envelope';
				END IF;
				IF jsonb_array_length(row_record.payload->'systems')<>1
					OR row_record.payload#>>'{systems,0,key,world}' IS DISTINCT FROM w
					OR row_record.payload#>>'{systems,0,key,address}' IS DISTINCT FROM row_record.address THEN
					RAISE EXCEPTION 'system-packed membership mismatch';
				END IF;
			ELSIF row_record.station_count IS NULL
				OR row_record.body_count<>(SELECT count(*) FROM edda_galaxy_v1.body_detail WHERE world=w AND system_address=row_record.address)
				OR row_record.station_count<>(SELECT count(*) FROM edda_galaxy_v1.station_detail WHERE world=w AND system_address=row_record.address) THEN
				RAISE EXCEPTION 'incomplete unpacked detail representation';
			END IF;
		END LOOP;
	END IF;
END $$;
