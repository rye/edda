-- Owner: edda-commander. Optional explicit profile; raw bytes remain in the
-- immutable filesystem archive. These are locators/checksums, never raw copies.
CREATE TABLE edda_commander.profile (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),id UUID NOT NULL UNIQUE,
 commander_id TEXT NOT NULL CHECK(commander_id~'^[A-Za-z0-9_.:-]{1,128}$'),
 collector_id TEXT NOT NULL CHECK(collector_id~'^[A-Za-z0-9_.:-]{1,128}$'),
 stream_id TEXT NOT NULL CHECK(stream_id~'^[A-Za-z0-9_.:-]{1,128}$'),
 max_history_records BIGINT NOT NULL CHECK(max_history_records BETWEEN 1 AND 5000000),
 max_raw_bytes BIGINT NOT NULL CHECK(max_raw_bytes BETWEEN 1 AND 1099511627776),
 max_archive_bytes BIGINT NOT NULL CHECK(max_archive_bytes BETWEEN 1 AND 1099511627776),
 max_artifacts BIGINT NOT NULL CHECK(max_artifacts BETWEEN 1 AND 1000000),
 checkpoint_bounds JSONB NOT NULL CHECK(jsonb_typeof(checkpoint_bounds)='object' AND octet_length(checkpoint_bounds::text)<=16384),
 max_checkpoint_bytes INTEGER NOT NULL CHECK(max_checkpoint_bytes BETWEEN 1024 AND 1048576),
 configuration JSONB NOT NULL CHECK(jsonb_typeof(configuration)='object' AND octet_length(configuration::text)<=16384)
);
CREATE TABLE edda_commander.progress (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),profile_id UUID NOT NULL REFERENCES edda_commander.profile(id),
 indexed_records BIGINT NOT NULL DEFAULT 0 CHECK(indexed_records>=0),indexed_raw_bytes BIGINT NOT NULL DEFAULT 0 CHECK(indexed_raw_bytes>=0),
 artifacts BIGINT NOT NULL DEFAULT 0 CHECK(artifacts>=0),artifact_bytes BIGINT NOT NULL DEFAULT 0 CHECK(artifact_bytes>=0),
 received_through NUMERIC(20,0) NOT NULL DEFAULT 0 CHECK(received_through BETWEEN 0 AND 18446744073709551615),
 highest_sequence NUMERIC(20,0) NOT NULL DEFAULT 0 CHECK(highest_sequence BETWEEN 0 AND 18446744073709551615),
 prefix_sha256 TEXT NOT NULL DEFAULT repeat('0',64) CHECK(prefix_sha256~'^[0-9a-f]{64}$'),
 active_generation UUID,bootstrap_complete BOOLEAN NOT NULL DEFAULT false
);
CREATE TABLE edda_commander.artifact (
 kind TEXT NOT NULL CHECK(kind IN ('legacy','batch')),key TEXT NOT NULL,
 sha256 TEXT NOT NULL CHECK(sha256~'^[0-9a-f]{64}$'),bytes BIGINT NOT NULL CHECK(bytes BETWEEN 1 AND 8388608),
 records INTEGER NOT NULL CHECK(records BETWEEN 1 AND 256),PRIMARY KEY(kind,key),
 CHECK((kind='legacy' AND key~'^[0-9]{20}\.json$' AND records=1) OR (kind='batch' AND key~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.json$'))
);
CREATE TABLE edda_commander.raw_index (
 source_sequence NUMERIC(20,0) PRIMARY KEY CHECK(source_sequence BETWEEN 1 AND 18446744073709551615),
 event_id TEXT NOT NULL UNIQUE CHECK(event_id~'^[0-9a-f]{64}$'),
 file_id BYTEA NOT NULL CHECK(octet_length(file_id) BETWEEN 1 AND 256),
 byte_offset NUMERIC(20,0) NOT NULL CHECK(byte_offset BETWEEN 0 AND 18446744073709551615),
 received_at_unix NUMERIC(20,0) NOT NULL CHECK(received_at_unix BETWEEN 0 AND 18446744073709551615),
 raw_bytes INTEGER NOT NULL CHECK(raw_bytes BETWEEN 1 AND 1048576),
 record_sha256 TEXT NOT NULL CHECK(record_sha256~'^[0-9a-f]{64}$'),
 artifact_kind TEXT NOT NULL,artifact_key TEXT NOT NULL,record_index INTEGER NOT NULL CHECK(record_index BETWEEN 0 AND 255),
 prefix_sha256 TEXT CHECK(prefix_sha256~'^[0-9a-f]{64}$'),
 FOREIGN KEY(artifact_kind,artifact_key) REFERENCES edda_commander.artifact(kind,key),
 UNIQUE(artifact_kind,artifact_key,record_index),CHECK(byte_offset+raw_bytes<=18446744073709551615)
);
CREATE TABLE edda_commander.generation (
 id UUID PRIMARY KEY,parser_version INTEGER NOT NULL CHECK(parser_version BETWEEN 1 AND 65535),
 reducer_version INTEGER NOT NULL CHECK(reducer_version BETWEEN 1 AND 65535),
 state TEXT NOT NULL CHECK(state IN ('building','active','retired')),
 created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE UNIQUE INDEX one_active_commander_generation ON edda_commander.generation((state)) WHERE state='active';
ALTER TABLE edda_commander.progress ADD FOREIGN KEY(active_generation) REFERENCES edda_commander.generation(id);
CREATE TABLE edda_commander.checkpoint (
 generation_id UUID PRIMARY KEY REFERENCES edda_commander.generation(id),
 processed_through NUMERIC(20,0) NOT NULL CHECK(processed_through BETWEEN 0 AND 18446744073709551615),
 prefix_sha256 TEXT NOT NULL CHECK(prefix_sha256~'^[0-9a-f]{64}$'),
 state_bytes BYTEA NOT NULL CHECK(octet_length(state_bytes) BETWEEN 2 AND 1048576),
 state_sha256 TEXT NOT NULL CHECK(state_sha256~'^[0-9a-f]{64}$'),
 confirmed_position FLOAT8[],observed_at TEXT,received_at_unix NUMERIC(20,0),
 updated_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),
 CHECK(confirmed_position IS NULL OR (array_ndims(confirmed_position)=1 AND cardinality(confirmed_position)=3 AND array_position(confirmed_position,NULL) IS NULL AND confirmed_position[1] BETWEEN -1e9 AND 1e9 AND confirmed_position[2] BETWEEN -1e9 AND 1e9 AND confirmed_position[3] BETWEEN -1e9 AND 1e9)),
 CHECK(observed_at IS NULL OR (octet_length(observed_at)<=64 AND observed_at!~'[[:cntrl:]]')),
 CHECK(received_at_unix IS NULL OR received_at_unix BETWEEN 0 AND 18446744073709551615),
 CHECK(confirmed_position IS NOT NULL OR (observed_at IS NULL AND received_at_unix IS NULL))
);

CREATE FUNCTION edda_commander.index_artifact(p_artifact JSONB,p_records JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE p edda_commander.profile%ROWTYPE;s edda_commander.progress%ROWTYPE;a edda_commander.artifact%ROWTYPE;old edda_commander.raw_index%ROWTYPE;v JSONB;
 k TEXT;artifact_name TEXT;hash TEXT;artifact_size BIGINT;n INTEGER;seq NUMERIC;offset_bytes NUMERIC;receipt_time NUMERIC;raw_size INTEGER;slot INTEGER;new_records INTEGER:=0;artifact_raw_bytes INTEGER:=0;
BEGIN
 IF p_artifact IS NULL OR p_records IS NULL OR jsonb_typeof(p_artifact) IS DISTINCT FROM 'object' OR jsonb_typeof(p_records) IS DISTINCT FROM 'array' OR octet_length(p_artifact::text)>4096 OR octet_length(p_records::text)>262144 OR jsonb_array_length(p_records) NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'invalid bounded commander receipt metadata';END IF;
 IF NOT(p_artifact ?& ARRAY['kind','key','sha256','bytes','records']) OR (p_artifact-ARRAY['kind','key','sha256','bytes','records'])<>'{}'::jsonb OR jsonb_typeof(p_artifact->'kind') IS DISTINCT FROM 'string' OR jsonb_typeof(p_artifact->'key') IS DISTINCT FROM 'string' OR jsonb_typeof(p_artifact->'sha256') IS DISTINCT FROM 'string' OR jsonb_typeof(p_artifact->'bytes') IS DISTINCT FROM 'number' OR jsonb_typeof(p_artifact->'records') IS DISTINCT FROM 'number' OR (p_artifact->'bytes')::text!~'^[0-9]{1,8}$' OR (p_artifact->'records')::text!~'^[0-9]{1,3}$' THEN RAISE EXCEPTION 'invalid typed artifact metadata';END IF;
 k:=p_artifact->>'kind';artifact_name:=p_artifact->>'key';hash:=p_artifact->>'sha256';artifact_size:=(p_artifact->>'bytes')::bigint;n:=(p_artifact->>'records')::integer;
 IF k NOT IN ('legacy','batch') OR hash!~'^[0-9a-f]{64}$' OR artifact_size NOT BETWEEN 1 AND 8388608 OR n<>jsonb_array_length(p_records) OR (k='legacy' AND (artifact_name!~'^[0-9]{20}\.json$' OR n<>1)) OR (k='batch' AND artifact_name!~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\.json$') THEN RAISE EXCEPTION 'invalid artifact identity/budget';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 SELECT * INTO STRICT p FROM edda_commander.profile WHERE singleton;SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;
 SELECT * INTO a FROM edda_commander.artifact WHERE kind=k AND artifact.key=artifact_name;
 IF FOUND THEN IF (a.sha256,a.bytes,a.records) IS DISTINCT FROM (hash,artifact_size,n) THEN RAISE EXCEPTION 'immutable raw artifact metadata conflict';END IF;
 ELSE
  IF s.artifacts>=p.max_artifacts OR s.artifact_bytes+artifact_size>p.max_archive_bytes THEN RAISE EXCEPTION 'commander artifact capacity reached; raw input retained';END IF;
  INSERT INTO edda_commander.artifact VALUES(k,artifact_name,hash,artifact_size,n);UPDATE edda_commander.progress SET artifacts=artifacts+1,artifact_bytes=artifact_bytes+artifact_size WHERE singleton;
 END IF;
 FOR v IN SELECT value FROM jsonb_array_elements(p_records) LOOP
  IF jsonb_typeof(v) IS DISTINCT FROM 'object' OR NOT(v ?& ARRAY['sequence','event_id','file_id_hex','byte_offset','received_at_unix','raw_bytes','record_sha256','record_index']) OR (v-ARRAY['sequence','event_id','file_id_hex','byte_offset','received_at_unix','raw_bytes','record_sha256','record_index'])<>'{}'::jsonb OR jsonb_typeof(v->'sequence') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'event_id') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'file_id_hex') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'byte_offset') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'received_at_unix') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'record_sha256') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'raw_bytes') IS DISTINCT FROM 'number' OR jsonb_typeof(v->'record_index') IS DISTINCT FROM 'number'
  OR v->>'sequence'!~'^[0-9]{1,20}$' OR v->>'byte_offset'!~'^[0-9]{1,20}$' OR v->>'received_at_unix'!~'^[0-9]{1,20}$' OR v->>'event_id'!~'^[0-9a-f]{64}$' OR v->>'record_sha256'!~'^[0-9a-f]{64}$' OR v->>'file_id_hex'!~'^[0-9a-f]+$' OR length(v->>'file_id_hex') NOT BETWEEN 2 AND 512 OR length(v->>'file_id_hex')%2<>0 OR (v->'raw_bytes')::text!~'^[0-9]{1,7}$' OR (v->'record_index')::text!~'^[0-9]{1,3}$' THEN RAISE EXCEPTION 'invalid typed raw locator metadata';END IF;
  seq:=(v->>'sequence')::numeric;offset_bytes:=(v->>'byte_offset')::numeric;receipt_time:=(v->>'received_at_unix')::numeric;raw_size:=(v->>'raw_bytes')::integer;slot:=(v->>'record_index')::integer;
  IF seq NOT BETWEEN 1 AND 18446744073709551615 OR offset_bytes NOT BETWEEN 0 AND 18446744073709551615 OR receipt_time NOT BETWEEN 0 AND 18446744073709551615 OR raw_size NOT BETWEEN 1 AND 1048576 OR offset_bytes+raw_size>18446744073709551615 OR slot NOT BETWEEN 0 AND n-1 OR (k='legacy' AND (slot<>0 OR artifact_name<>lpad(seq::text,20,'0')||'.json')) THEN RAISE EXCEPTION 'raw locator scope/budget invalid';END IF;
  artifact_raw_bytes:=artifact_raw_bytes+raw_size;IF artifact_raw_bytes>4194304 THEN RAISE EXCEPTION 'commander raw artifact logical byte capacity reached';END IF;
  SELECT * INTO old FROM edda_commander.raw_index WHERE source_sequence=seq;
  IF FOUND THEN
   IF (old.event_id,old.file_id,old.byte_offset,old.received_at_unix,old.raw_bytes,old.record_sha256) IS DISTINCT FROM (v->>'event_id',decode(v->>'file_id_hex','hex'),offset_bytes,receipt_time,raw_size,v->>'record_sha256') THEN RAISE EXCEPTION 'immutable commander sequence/content conflict';END IF;
  ELSE
   IF s.indexed_records+new_records>=p.max_history_records OR s.indexed_raw_bytes+raw_size>p.max_raw_bytes THEN RAISE EXCEPTION 'commander history capacity reached; raw input retained';END IF;
   INSERT INTO edda_commander.raw_index(source_sequence,event_id,file_id,byte_offset,received_at_unix,raw_bytes,record_sha256,artifact_kind,artifact_key,record_index) VALUES(seq,v->>'event_id',decode(v->>'file_id_hex','hex'),offset_bytes,receipt_time,raw_size,v->>'record_sha256',k,artifact_name,slot);
   new_records:=new_records+1;s.indexed_raw_bytes:=s.indexed_raw_bytes+raw_size;s.highest_sequence:=greatest(s.highest_sequence,seq);
  END IF;
 END LOOP;
 UPDATE edda_commander.progress SET indexed_records=indexed_records+new_records,indexed_raw_bytes=s.indexed_raw_bytes,highest_sequence=s.highest_sequence WHERE singleton;
 RETURN jsonb_build_object('indexed',new_records,'duplicates',n-new_records,'raw_content_copied',false);
END $$;

CREATE FUNCTION edda_commander.advance_receipt(p_limit INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE s edda_commander.progress%ROWTYPE;r edda_commander.raw_index%ROWTYPE;i INTEGER:=0;
BEGIN
 IF p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'invalid bounded receipt progress step';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;
 WHILE i<p_limit AND s.received_through<18446744073709551615 LOOP
  SELECT * INTO r FROM edda_commander.raw_index WHERE source_sequence=s.received_through+1;EXIT WHEN NOT FOUND;
  s.received_through:=r.source_sequence;s.prefix_sha256:=encode(sha256(convert_to(s.prefix_sha256||':'||r.source_sequence::text||':'||r.record_sha256,'UTF8')),'hex');
  UPDATE edda_commander.raw_index SET prefix_sha256=s.prefix_sha256 WHERE source_sequence=r.source_sequence;i:=i+1;
 END LOOP;
 UPDATE edda_commander.progress SET received_through=s.received_through,prefix_sha256=s.prefix_sha256 WHERE singleton;
 RETURN jsonb_build_object('advanced',i,'received_through',s.received_through::text,'highest_sequence',s.highest_sequence::text,'prefix_sha256',s.prefix_sha256,'transport_gap',s.received_through<s.highest_sequence);
END $$;
CREATE FUNCTION edda_commander.raw_page(p_after NUMERIC,p_limit INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE result JSONB;
BEGIN
 IF p_after IS NULL OR p_after<>trunc(p_after) OR p_after NOT BETWEEN 0 AND 18446744073709551615 OR p_limit IS NULL OR p_limit NOT BETWEEN 1 AND 256 THEN RAISE EXCEPTION 'invalid bounded private replay page';END IF;
 SELECT coalesce(jsonb_agg(jsonb_build_object('sequence',r.source_sequence::text,'event_id',r.event_id,'file_id_hex',encode(r.file_id,'hex'),'byte_offset',r.byte_offset::text,'received_at_unix',r.received_at_unix::text,'raw_bytes',r.raw_bytes,'record_sha256',r.record_sha256,'artifact_kind',r.artifact_kind,'artifact_key',r.artifact_key,'record_index',r.record_index,'prefix_sha256',r.prefix_sha256,'artifact_sha256',a.sha256,'artifact_bytes',a.bytes,'artifact_records',a.records) ORDER BY r.source_sequence),'[]'::jsonb) INTO result
 FROM (SELECT q.*,sum(raw_bytes) OVER(ORDER BY source_sequence) AS running_bytes FROM (SELECT * FROM edda_commander.raw_index WHERE source_sequence>p_after AND source_sequence<=(SELECT received_through FROM edda_commander.progress WHERE singleton) ORDER BY source_sequence LIMIT p_limit) q) r JOIN edda_commander.artifact a ON a.kind=r.artifact_kind AND a.key=r.artifact_key WHERE running_bytes<=4194304;
 RETURN result;
END $$;

CREATE FUNCTION edda_commander.operator() RETURNS BOOLEAN LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT coalesce((SELECT rolsuper FROM pg_catalog.pg_roles WHERE rolname=session_user),false) OR pg_catalog.pg_has_role(session_user,'pg_database_owner','MEMBER')
$$;
CREATE FUNCTION edda_commander.new_generation(p_parser INTEGER,p_reducer INTEGER) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE token UUID;
BEGIN
 IF NOT edda_commander.operator() THEN RAISE EXCEPTION 'commander rebuild requires explicit offline operator';END IF;
 IF p_parser IS NULL OR p_reducer IS NULL OR p_parser NOT BETWEEN 1 AND 65535 OR p_reducer NOT BETWEEN 1 AND 65535 THEN RAISE EXCEPTION 'invalid parser/reducer version';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 IF NOT EXISTS(SELECT 1 FROM edda_commander.profile WHERE singleton) THEN RAISE EXCEPTION 'commander profile is unconfigured';END IF;
 IF (SELECT count(*) FROM edda_commander.generation)>=4 THEN RAISE EXCEPTION 'commander generation history capacity reached';END IF;
 token:=gen_random_uuid();INSERT INTO edda_commander.generation VALUES(token,p_parser,p_reducer,'building',clock_timestamp());RETURN token;
END $$;
CREATE FUNCTION edda_commander.finish_bootstrap(p_artifacts BIGINT,p_bytes BIGINT) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE s edda_commander.progress%ROWTYPE;
BEGIN
 IF NOT edda_commander.operator() THEN RAISE EXCEPTION 'commander bootstrap requires explicit offline operator';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;
 IF p_artifacts IS NULL OR p_bytes IS NULL OR s.artifacts<>p_artifacts OR s.artifact_bytes<>p_bytes THEN RAISE EXCEPTION 'commander bootstrap EOF inventory mismatch';END IF;
 UPDATE edda_commander.progress SET bootstrap_complete=true WHERE singleton;
END $$;
CREATE FUNCTION edda_commander.begin_bootstrap() RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 IF NOT edda_commander.operator() THEN RAISE EXCEPTION 'commander bootstrap requires explicit offline operator';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 UPDATE edda_commander.progress SET bootstrap_complete=false WHERE singleton;
END $$;

CREATE FUNCTION edda_commander.save_checkpoint(p_generation UUID,p_previous NUMERIC,p_through NUMERIC,p_prefix TEXT,p_state BYTEA,p_interest JSONB,p_parser INTEGER,p_reducer INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE p edda_commander.profile%ROWTYPE;s edda_commander.progress%ROWTYPE;g edda_commander.generation%ROWTYPE;c edda_commander.checkpoint%ROWTYPE;
 position FLOAT8[];observation TEXT;receipt_time NUMERIC;expected_prefix TEXT;state_hash TEXT;has_checkpoint BOOLEAN;
BEGIN
 IF p_generation IS NULL OR p_previous IS NULL OR p_through IS NULL OR p_previous<>trunc(p_previous) OR p_through<>trunc(p_through) OR p_previous NOT BETWEEN 0 AND 18446744073709551615 OR p_through NOT BETWEEN 0 AND 18446744073709551615 OR p_prefix IS NULL OR p_prefix!~'^[0-9a-f]{64}$' OR p_state IS NULL OR octet_length(p_state) NOT BETWEEN 2 AND 1048576 OR p_interest IS NULL OR jsonb_typeof(p_interest) IS DISTINCT FROM 'object' OR octet_length(p_interest::text)>4096 OR NOT(p_interest ?& ARRAY['confirmed_position','observed_at','received_at_unix']) OR (p_interest-ARRAY['confirmed_position','observed_at','received_at_unix'])<>'{}'::jsonb THEN RAISE EXCEPTION 'invalid bounded commander checkpoint envelope';END IF;
 IF p_interest->'confirmed_position'<>'null'::jsonb THEN
  IF jsonb_typeof(p_interest->'confirmed_position') IS DISTINCT FROM 'object' OR NOT((p_interest->'confirmed_position') ?& ARRAY['x','y','z']) OR ((p_interest->'confirmed_position')-ARRAY['x','y','z'])<>'{}'::jsonb OR jsonb_typeof(p_interest->'confirmed_position'->'x') IS DISTINCT FROM 'number' OR jsonb_typeof(p_interest->'confirmed_position'->'y') IS DISTINCT FROM 'number' OR jsonb_typeof(p_interest->'confirmed_position'->'z') IS DISTINCT FROM 'number' THEN RAISE EXCEPTION 'invalid normalized interest position';END IF;
  position:=ARRAY[(p_interest->'confirmed_position'->>'x')::float8,(p_interest->'confirmed_position'->>'y')::float8,(p_interest->'confirmed_position'->>'z')::float8];
  IF NOT(position[1] BETWEEN -1e9 AND 1e9 AND position[2] BETWEEN -1e9 AND 1e9 AND position[3] BETWEEN -1e9 AND 1e9) THEN RAISE EXCEPTION 'interest position outside finite bounds';END IF;
 END IF;
 IF p_interest->'observed_at'<>'null'::jsonb THEN
  IF jsonb_typeof(p_interest->'observed_at') IS DISTINCT FROM 'string' THEN RAISE EXCEPTION 'invalid normalized observation time';END IF;observation:=p_interest->>'observed_at';
  IF octet_length(observation)>64 OR observation~'[[:cntrl:]]' THEN RAISE EXCEPTION 'invalid bounded observation time';END IF;
 END IF;
 IF p_interest->'received_at_unix'<>'null'::jsonb THEN
  IF jsonb_typeof(p_interest->'received_at_unix') IS DISTINCT FROM 'string' OR p_interest->>'received_at_unix'!~'^[0-9]{1,20}$' THEN RAISE EXCEPTION 'invalid receipt time';END IF;receipt_time:=(p_interest->>'received_at_unix')::numeric;
  IF receipt_time NOT BETWEEN 0 AND 18446744073709551615 THEN RAISE EXCEPTION 'receipt time exceeds unsigned range';END IF;
 END IF;
 IF position IS NULL AND (observation IS NOT NULL OR receipt_time IS NOT NULL) THEN RAISE EXCEPTION 'unlocated checkpoint cannot claim location times';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 SELECT * INTO STRICT p FROM edda_commander.profile WHERE singleton;SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;SELECT * INTO STRICT g FROM edda_commander.generation WHERE id=p_generation FOR UPDATE;
 IF p_parser IS NULL OR p_reducer IS NULL OR g.parser_version<>p_parser OR g.reducer_version<>p_reducer OR g.state='retired' OR (g.state='building' AND NOT edda_commander.operator()) OR (g.state='active' AND s.active_generation IS DISTINCT FROM g.id) OR octet_length(p_state)>p.max_checkpoint_bytes OR p_through>s.received_through THEN RAISE EXCEPTION 'checkpoint generation/scope/capacity is not writable';END IF;
 expected_prefix:=CASE WHEN p_through=0 THEN repeat('0',64) ELSE (SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=p_through) END;
 IF expected_prefix IS DISTINCT FROM p_prefix THEN RAISE EXCEPTION 'checkpoint raw prefix proof differs';END IF;
 state_hash:=encode(sha256(p_state),'hex');SELECT * INTO c FROM edda_commander.checkpoint WHERE generation_id=g.id FOR UPDATE;has_checkpoint:=FOUND;
 IF has_checkpoint AND c.processed_through=p_through THEN
  IF (c.prefix_sha256,c.state_sha256,c.confirmed_position,c.observed_at,c.received_at_unix) IS DISTINCT FROM (p_prefix,state_hash,position,observation,receipt_time) THEN RAISE EXCEPTION 'checkpoint retry content conflict';END IF;
  RETURN jsonb_build_object('status','coalesced','processed_through',p_through::text,'state_sha256',state_hash);
 END IF;
 IF (has_checkpoint AND c.processed_through<>p_previous) OR (NOT has_checkpoint AND p_previous<>0) OR p_through<p_previous OR p_through>p_previous+256 OR (has_checkpoint AND p_through=p_previous) THEN RAISE EXCEPTION 'checkpoint applied-prefix compare-and-swap failed';END IF;
 INSERT INTO edda_commander.checkpoint(generation_id,processed_through,prefix_sha256,state_bytes,state_sha256,confirmed_position,observed_at,received_at_unix) VALUES(g.id,p_through,p_prefix,p_state,state_hash,position,observation,receipt_time)
 ON CONFLICT(generation_id) DO UPDATE SET processed_through=EXCLUDED.processed_through,prefix_sha256=EXCLUDED.prefix_sha256,state_bytes=EXCLUDED.state_bytes,state_sha256=EXCLUDED.state_sha256,confirmed_position=EXCLUDED.confirmed_position,observed_at=EXCLUDED.observed_at,received_at_unix=EXCLUDED.received_at_unix,updated_at=clock_timestamp();
 RETURN jsonb_build_object('status','checkpointed','processed_through',p_through::text,'state_sha256',state_hash);
END $$;
CREATE FUNCTION edda_commander.activate_generation(p_generation UUID,p_expected UUID) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE s edda_commander.progress%ROWTYPE;c edda_commander.checkpoint%ROWTYPE;p edda_commander.profile%ROWTYPE;
BEGIN
 IF NOT edda_commander.operator() THEN RAISE EXCEPTION 'commander activation requires explicit offline operator';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;SELECT * INTO STRICT p FROM edda_commander.profile WHERE singleton;
 SELECT * INTO STRICT c FROM edda_commander.checkpoint WHERE generation_id=p_generation;
 IF NOT s.bootstrap_complete OR s.active_generation IS DISTINCT FROM p_expected OR c.processed_through<>s.received_through OR c.prefix_sha256<>s.prefix_sha256 OR NOT EXISTS(SELECT 1 FROM edda_commander.generation WHERE id=p_generation AND state='building') THEN RAISE EXCEPTION 'commander generation activation prefix/CAS/EOF mismatch';END IF;
 UPDATE edda_commander.generation SET state='retired' WHERE id=s.active_generation;UPDATE edda_commander.generation SET state='active' WHERE id=p_generation;UPDATE edda_commander.progress SET active_generation=p_generation WHERE singleton;
 RETURN jsonb_build_object('generation_id',p_generation,'source_generation',encode(sha256(convert_to('edda-commander-v1:'||p.id::text||':'||p_generation::text,'UTF8')),'hex'),'processed_through',c.processed_through::text,'activated',true,'default_api_activated',false);
END $$;

CREATE VIEW edda_commander.active_context AS
 SELECT p.commander_id,g.id AS generation_id,g.parser_version,g.reducer_version,c.processed_through,s.received_through,s.highest_sequence,c.processed_through<s.highest_sequence AS transport_gap,c.state_bytes,c.state_sha256
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
CREATE VIEW edda_commander.active_interest AS
 SELECT p.commander_id,encode(sha256(convert_to('edda-commander-v1:'||p.id::text||':'||g.id::text,'UTF8')),'hex') AS source_generation,c.processed_through AS source_revision,c.confirmed_position,c.observed_at,c.received_at_unix,c.processed_through<s.highest_sequence AS transport_gap
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_commander FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_commander FROM PUBLIC;
