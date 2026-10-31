-- Optional commander online authority. Raw content remains only in immutable
-- filesystem artifacts. This stores a bounded recovery intent and receipt facts.
ALTER TABLE edda_commander.progress ADD COLUMN receipt_through NUMERIC(20,0) NOT NULL DEFAULT 0 CHECK(receipt_through BETWEEN 0 AND 18446744073709551615);
ALTER TABLE edda_commander.artifact ADD COLUMN receipt_token UUID UNIQUE;
CREATE TABLE edda_commander.receipt_extent (
 first_sequence NUMERIC(20,0) PRIMARY KEY CHECK(first_sequence BETWEEN 1 AND 18446744073709551615),
 last_sequence NUMERIC(20,0) NOT NULL UNIQUE CHECK(last_sequence BETWEEN first_sequence AND 18446744073709551615)
);
INSERT INTO edda_commander.receipt_extent
 SELECT min(source_sequence),max(source_sequence) FROM
 (SELECT source_sequence,source_sequence-row_number() OVER(ORDER BY source_sequence) AS part FROM edda_commander.raw_index) r GROUP BY part;
DO $$ BEGIN IF (SELECT count(*) FROM edda_commander.receipt_extent)>100000 THEN RAISE EXCEPTION 'commander receipt gap capacity reached';END IF;END $$;
UPDATE edda_commander.progress SET receipt_through=coalesce((SELECT last_sequence FROM edda_commander.receipt_extent WHERE first_sequence=1),0);
CREATE FUNCTION edda_commander.valid_archive_identity(p_identity JSONB) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE k TEXT;v NUMERIC;
BEGIN
 IF p_identity IS NULL OR jsonb_typeof(p_identity) IS DISTINCT FROM 'object' OR NOT(p_identity ?& ARRAY['root_device','root_inode','lock_device','lock_inode']) OR (p_identity-ARRAY['root_device','root_inode','lock_device','lock_inode'])<>'{}'::jsonb THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['root_device','root_inode','lock_device','lock_inode'] LOOP
  IF jsonb_typeof(p_identity->k) IS DISTINCT FROM 'number' OR (p_identity->k)::text!~'^[0-9]{1,20}$' THEN RETURN false;END IF;
  v:=(p_identity->>k)::numeric;IF v NOT BETWEEN 0 AND 18446744073709551615 OR (k IN ('root_inode','lock_inode') AND v=0) THEN RETURN false;END IF;
 END LOOP;
 RETURN p_identity->'root_device'=p_identity->'lock_device';
END $$;
CREATE TABLE edda_commander.api_authority (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),authority_id UUID NOT NULL UNIQUE CHECK(authority_id<>'00000000-0000-0000-0000-000000000000'),
 profile_id UUID NOT NULL REFERENCES edda_commander.profile(id),generation_id UUID NOT NULL REFERENCES edda_commander.generation(id),
 filesystem JSONB NOT NULL CHECK(edda_commander.valid_archive_identity(filesystem)),
 configured_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE TABLE edda_commander.pending_receipt (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),token UUID NOT NULL UNIQUE CHECK(token<>'00000000-0000-0000-0000-000000000000'),
 artifact JSONB NOT NULL CHECK(jsonb_typeof(artifact)='object' AND octet_length(artifact::text)<=4096),
 records JSONB NOT NULL CHECK(jsonb_typeof(records)='array' AND jsonb_array_length(records) BETWEEN 1 AND 256 AND octet_length(records::text)<=262144),
 prepared_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
ALTER FUNCTION edda_commander.activate_generation(UUID,UUID) RENAME TO activate_generation_unchecked;
CREATE FUNCTION edda_commander.activate_generation(p_generation UUID,p_expected UUID) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 IF NOT edda_commander.operator() THEN RAISE EXCEPTION 'commander activation requires explicit offline operator';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 IF EXISTS(SELECT 1 FROM edda_commander.api_authority) THEN RAISE EXCEPTION 'bound API generation is immutable; explicit future authority rebind required';END IF;
 RETURN edda_commander.activate_generation_unchecked(p_generation,p_expected);
END $$;
CREATE FUNCTION edda_commander.require_durable_write() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF current_setting('fsync')<>'on' OR current_setting('full_page_writes')<>'on' OR current_setting('synchronous_commit')<>'on' OR pg_is_in_recovery() THEN RAISE EXCEPTION 'receipt write requires durable writable PostgreSQL and synchronous_commit=on';END IF;
END $$;
CREATE FUNCTION edda_commander.require_writer_session() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF NOT EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid=pg_backend_pid()) THEN RAISE EXCEPTION 'commander write requires the active database writer session';END IF;
END $$;
ALTER FUNCTION edda_commander.advance_receipt(INTEGER) RENAME TO advance_receipt_unchecked;
CREATE FUNCTION edda_commander.advance_receipt(p_limit INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 IF EXISTS(SELECT 1 FROM edda_commander.api_authority) AND NOT edda_commander.operator() THEN PERFORM edda_commander.require_writer_session();END IF;
 RETURN edda_commander.advance_receipt_unchecked(p_limit);
END $$;
ALTER FUNCTION edda_commander.save_checkpoint(UUID,NUMERIC,NUMERIC,TEXT,BYTEA,JSONB,INTEGER,INTEGER) RENAME TO save_checkpoint_unchecked;
CREATE FUNCTION edda_commander.save_checkpoint(p_generation UUID,p_previous NUMERIC,p_through NUMERIC,p_prefix TEXT,p_state BYTEA,p_interest JSONB,p_parser INTEGER,p_reducer INTEGER) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 IF EXISTS(SELECT 1 FROM edda_commander.api_authority) AND NOT edda_commander.operator() THEN PERFORM edda_commander.require_writer_session();END IF;
 RETURN edda_commander.save_checkpoint_unchecked(p_generation,p_previous,p_through,p_prefix,p_state,p_interest,p_parser,p_reducer);
END $$;
-- Internal ports are never granted to a service. Keep the original public
-- signature for offline bootstrap; online writers must use the receipt protocol.
ALTER FUNCTION edda_commander.index_artifact(JSONB,JSONB) RENAME TO index_artifact_unchecked;
CREATE FUNCTION edda_commander.index_artifact(p_artifact JSONB,p_records JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM edda_commander.api_authority) AND NOT edda_commander.operator() THEN RAISE EXCEPTION 'online receipt authority requires durable intent';END IF;
 RETURN edda_commander.index_artifact_unchecked(p_artifact,p_records);
END $$;
CREATE FUNCTION edda_commander.receipt_extents_add(p_records JSONB) RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE v JSONB;n NUMERIC;lo NUMERIC;hi NUMERIC;
BEGIN
 FOR v IN SELECT value FROM jsonb_array_elements(p_records) LOOP
  n:=(v->>'sequence')::numeric;
  IF (SELECT last_sequence>=n FROM edda_commander.receipt_extent WHERE first_sequence<=n ORDER BY first_sequence DESC LIMIT 1) THEN CONTINUE;END IF;
  SELECT first_sequence INTO lo FROM edda_commander.receipt_extent WHERE last_sequence=n-1;
  SELECT last_sequence INTO hi FROM edda_commander.receipt_extent WHERE first_sequence=n+1;
  DELETE FROM edda_commander.receipt_extent WHERE last_sequence=n-1 OR first_sequence=n+1;
  INSERT INTO edda_commander.receipt_extent VALUES(coalesce(lo,n),coalesce(hi,n));
 END LOOP;
 IF (SELECT count(*) FROM edda_commander.receipt_extent)>100000 THEN RAISE EXCEPTION 'commander receipt gap capacity reached';END IF;
 UPDATE edda_commander.progress SET receipt_through=coalesce((SELECT last_sequence FROM edda_commander.receipt_extent WHERE first_sequence=1),0) WHERE singleton;
END $$;
-- Bootstrap continues to use the existing indexing port, so keep extents in
-- sync there too, including repositories created before optional API preparation.
CREATE OR REPLACE FUNCTION edda_commander.index_artifact(p_artifact JSONB,p_records JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE result JSONB;
BEGIN
 IF EXISTS(SELECT 1 FROM edda_commander.api_authority) AND NOT edda_commander.operator() THEN RAISE EXCEPTION 'online receipt authority requires durable intent';END IF;
 result:=edda_commander.index_artifact_unchecked(p_artifact,p_records);PERFORM edda_commander.receipt_extents_add(p_records);RETURN result;
END $$;
CREATE FUNCTION edda_commander.bind_api_authority(p_authority UUID,p_generation UUID,p_filesystem JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE s edda_commander.progress%ROWTYPE;a edda_commander.api_authority%ROWTYPE;
BEGIN
 PERFORM edda_commander.require_durable_write();
 IF NOT edda_commander.operator() OR p_authority IS NULL OR p_generation IS NULL THEN RAISE EXCEPTION 'API preparation requires explicit offline operator';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 IF NOT edda_commander.valid_archive_identity(p_filesystem) THEN RAISE EXCEPTION 'invalid physical archive identity';END IF;
 IF EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid<>pg_backend_pid()) THEN RAISE EXCEPTION 'another database writer session is active';END IF;
 SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;
 IF NOT s.bootstrap_complete OR s.active_generation IS DISTINCT FROM p_generation OR s.received_through<>s.receipt_through OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt) OR NOT EXISTS(SELECT 1 FROM edda_commander.checkpoint c JOIN edda_commander.generation g ON g.id=c.generation_id WHERE g.id=p_generation AND g.state='active' AND g.parser_version=1 AND g.reducer_version=1 AND c.processed_through=s.receipt_through AND c.prefix_sha256=s.prefix_sha256) THEN RAISE EXCEPTION 'API authority requires complete compatible active checkpoint';END IF;
 SELECT * INTO a FROM edda_commander.api_authority WHERE singleton;
 IF FOUND AND (a.authority_id,a.profile_id,a.generation_id,a.filesystem) IS DISTINCT FROM (p_authority,s.profile_id,p_generation,p_filesystem) THEN RAISE EXCEPTION 'API authority binding is immutable';END IF;
 INSERT INTO edda_commander.api_authority(singleton,authority_id,profile_id,generation_id,filesystem) VALUES(true,p_authority,s.profile_id,p_generation,p_filesystem) ON CONFLICT(singleton) DO NOTHING;
 RETURN jsonb_build_object('authority_id',p_authority,'profile_id',s.profile_id,'generation_id',p_generation,'filesystem',p_filesystem);
END $$;
CREATE FUNCTION edda_commander.receipt_status() RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('authority_id',a.authority_id,'profile_id',s.profile_id,'generation_id',s.active_generation,'filesystem',a.filesystem,'receipt_through',s.receipt_through::text,'hashed_through',s.received_through::text,'highest_sequence',s.highest_sequence::text,'processed_through',coalesce(c.processed_through,0)::text,'pending',CASE WHEN q.token IS NULL THEN NULL ELSE jsonb_build_object('token',q.token,'artifact',q.artifact,'records',q.records) END)
 FROM edda_commander.progress s LEFT JOIN edda_commander.api_authority a ON a.singleton LEFT JOIN edda_commander.pending_receipt q ON q.singleton LEFT JOIN edda_commander.checkpoint c ON c.generation_id=s.active_generation WHERE s.singleton
$$;
CREATE FUNCTION edda_commander.receipt_outcome(p_token UUID) RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('token',a.receipt_token,'artifact',jsonb_build_object('kind',a.kind,'key',a.key,'sha256',a.sha256,'bytes',a.bytes,'records',a.records),'records',(SELECT jsonb_agg(jsonb_build_object('sequence',r.source_sequence::text,'event_id',r.event_id,'file_id_hex',encode(r.file_id,'hex'),'byte_offset',r.byte_offset::text,'received_at_unix',r.received_at_unix::text,'raw_bytes',r.raw_bytes,'record_sha256',r.record_sha256,'record_index',r.record_index) ORDER BY r.record_index) FROM edda_commander.raw_index r WHERE r.artifact_kind=a.kind AND r.artifact_key=a.key))
 FROM edda_commander.artifact a WHERE a.receipt_token=p_token
$$;
CREATE FUNCTION edda_commander.prepare_receipt(p_authority UUID,p_token UUID,p_artifact JSONB,p_records JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE q edda_commander.pending_receipt%ROWTYPE;receipt JSONB;prior UUID;
BEGIN
 PERFORM edda_commander.require_durable_write();
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 PERFORM edda_commander.require_writer_session();
 IF p_authority IS NULL OR p_token IS NULL OR NOT EXISTS(SELECT 1 FROM edda_commander.api_authority a JOIN edda_commander.progress s ON s.profile_id=a.profile_id AND s.active_generation=a.generation_id AND s.bootstrap_complete WHERE a.authority_id=p_authority) THEN RAISE EXCEPTION 'receipt authority does not match active complete generation';END IF;
 SELECT receipt_token INTO prior FROM edda_commander.artifact WHERE kind=p_artifact->>'kind' AND key=p_artifact->>'key';
 IF prior IS NOT NULL THEN
  IF prior<>p_token THEN RAISE EXCEPTION 'immutable receipt token differs';END IF;
  IF edda_commander.receipt_outcome(p_token) IS DISTINCT FROM jsonb_build_object('token',p_token,'artifact',p_artifact,'records',p_records) THEN RAISE EXCEPTION 'committed receipt retry metadata differs';END IF;
  RETURN jsonb_build_object('status','committed','token',p_token);
 END IF;
 SELECT * INTO q FROM edda_commander.pending_receipt WHERE singleton;
 IF FOUND THEN
  IF q.token<>p_token OR q.artifact IS DISTINCT FROM p_artifact OR q.records IS DISTINCT FROM p_records THEN RAISE EXCEPTION 'another receipt is pending; recover before accepting new data';END IF;
  RETURN jsonb_build_object('status','prepared','token',p_token);
 END IF;
 -- Exercise the exact owning validation/capacity port in a subtransaction and
 -- roll its provisional metadata back. Only the single bounded intent persists.
 BEGIN
  receipt:=edda_commander.index_artifact_unchecked(p_artifact,p_records);
  PERFORM edda_commander.receipt_extents_add(p_records);
  RAISE EXCEPTION USING ERRCODE='ED027',MESSAGE='validation only';
 EXCEPTION WHEN SQLSTATE 'ED027' THEN NULL;END;
 IF p_artifact->>'kind'<>'batch' OR (receipt->>'indexed')::integer<>jsonb_array_length(p_records) THEN RAISE EXCEPTION 'online receipt must contain only new immutable sequence facts';END IF;
 INSERT INTO edda_commander.pending_receipt(singleton,token,artifact,records) VALUES(true,p_token,p_artifact,p_records);
 RETURN jsonb_build_object('status','prepared','token',p_token);
END $$;
CREATE FUNCTION edda_commander.commit_receipt(p_authority UUID,p_token UUID) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE q edda_commander.pending_receipt%ROWTYPE;result JSONB;
BEGIN
 PERFORM edda_commander.require_durable_write();
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 PERFORM edda_commander.require_writer_session();
 IF p_authority IS NULL OR p_token IS NULL OR NOT EXISTS(SELECT 1 FROM edda_commander.api_authority a JOIN edda_commander.progress s ON s.profile_id=a.profile_id AND s.active_generation=a.generation_id AND s.bootstrap_complete WHERE a.authority_id=p_authority) THEN RAISE EXCEPTION 'receipt authority does not match active complete generation';END IF;
 SELECT * INTO q FROM edda_commander.pending_receipt WHERE singleton;
 IF NOT FOUND THEN
  IF NOT EXISTS(SELECT 1 FROM edda_commander.artifact WHERE receipt_token=p_token) THEN RAISE EXCEPTION 'unknown receipt token';END IF;
  RETURN jsonb_build_object('status','committed','token',p_token,'coalesced',true);
 END IF;
 IF q.token<>p_token THEN RAISE EXCEPTION 'pending receipt token differs';END IF;
 result:=edda_commander.index_artifact_unchecked(q.artifact,q.records);PERFORM edda_commander.receipt_extents_add(q.records);
 UPDATE edda_commander.artifact SET receipt_token=p_token WHERE kind=q.artifact->>'kind' AND key=q.artifact->>'key';
 DELETE FROM edda_commander.pending_receipt WHERE singleton;
 RETURN jsonb_build_object('status','committed','token',p_token,'indexed',result->'indexed');
END $$;
CREATE FUNCTION edda_commander.abort_receipt(p_authority UUID,p_token UUID) RETURNS VOID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 PERFORM edda_commander.require_durable_write();
 PERFORM pg_catalog.pg_advisory_xact_lock(734781943::pg_catalog.int8);
 PERFORM edda_commander.require_writer_session();
 IF p_authority IS NULL OR p_token IS NULL OR NOT EXISTS(SELECT 1 FROM edda_commander.api_authority a JOIN edda_commander.progress s ON s.profile_id=a.profile_id AND s.active_generation=a.generation_id AND s.bootstrap_complete WHERE a.authority_id=p_authority) THEN RAISE EXCEPTION 'receipt authority does not match active complete generation';END IF;
 IF EXISTS(SELECT 1 FROM edda_commander.artifact WHERE receipt_token=p_token) THEN RAISE EXCEPTION 'committed receipt cannot be aborted';END IF;
 IF EXISTS(SELECT 1 FROM edda_commander.pending_receipt WHERE token<>p_token) THEN RAISE EXCEPTION 'pending receipt token differs';END IF;
 DELETE FROM edda_commander.pending_receipt WHERE token=p_token;
END $$;
CREATE FUNCTION edda_commander.lookup_receipts(p_sequences JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
DECLARE v JSONB;result JSONB;
BEGIN
 IF p_sequences IS NULL OR jsonb_typeof(p_sequences) IS DISTINCT FROM 'array' OR jsonb_array_length(p_sequences) NOT BETWEEN 1 AND 256 OR octet_length(p_sequences::text)>8192 THEN RAISE EXCEPTION 'invalid receipt lookup bound';END IF;
 FOR v IN SELECT value FROM jsonb_array_elements(p_sequences) LOOP IF jsonb_typeof(v) IS DISTINCT FROM 'string' OR v#>>'{}'!~'^[0-9]{1,20}$' OR (v#>>'{}')::numeric NOT BETWEEN 1 AND 18446744073709551615 THEN RAISE EXCEPTION 'invalid receipt lookup sequence';END IF;END LOOP;
 SELECT coalesce(jsonb_agg(jsonb_build_object('sequence',r.source_sequence::text,'event_id',r.event_id,'file_id_hex',encode(r.file_id,'hex'),'byte_offset',r.byte_offset::text,'received_at_unix',r.received_at_unix::text,'raw_bytes',r.raw_bytes,'record_sha256',r.record_sha256,'record_index',r.record_index) ORDER BY r.source_sequence),'[]'::jsonb) INTO result FROM edda_commander.raw_index r WHERE source_sequence IN (SELECT (value#>>'{}')::numeric FROM jsonb_array_elements(p_sequences));
 RETURN result;
END $$;
CREATE FUNCTION edda_commander.lookup_event_sequences(p_events JSONB) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
DECLARE v JSONB;result JSONB;
BEGIN
 IF p_events IS NULL OR jsonb_typeof(p_events) IS DISTINCT FROM 'array' OR jsonb_array_length(p_events) NOT BETWEEN 1 AND 256 OR octet_length(p_events::text)>32768 THEN RAISE EXCEPTION 'invalid event lookup bound';END IF;
 FOR v IN SELECT value FROM jsonb_array_elements(p_events) LOOP IF jsonb_typeof(v) IS DISTINCT FROM 'string' OR v#>>'{}'!~'^[0-9a-f]{64}$' THEN RAISE EXCEPTION 'invalid event lookup identity';END IF;END LOOP;
 SELECT coalesce(jsonb_object_agg(event_id,source_sequence::text),'{}'::jsonb) INTO result FROM edda_commander.raw_index WHERE event_id IN (SELECT value#>>'{}' FROM jsonb_array_elements(p_events));RETURN result;
END $$;
CREATE OR REPLACE VIEW edda_commander.active_context AS
 SELECT p.commander_id,g.id AS generation_id,g.parser_version,g.reducer_version,c.processed_through,s.receipt_through AS received_through,s.highest_sequence,(c.processed_through<s.highest_sequence OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt)) AS transport_gap,c.state_bytes,c.state_sha256
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
CREATE OR REPLACE VIEW edda_commander.active_interest AS
 SELECT p.commander_id,encode(sha256(convert_to('edda-commander-v1:'||p.id::text||':'||g.id::text,'UTF8')),'hex') AS source_generation,c.processed_through AS source_revision,c.confirmed_position,c.observed_at,c.received_at_unix,(c.processed_through<s.highest_sequence OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt)) AS transport_gap
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_commander FROM PUBLIC;
REVOKE ALL ON ALL FUNCTIONS IN SCHEMA edda_commander FROM PUBLIC;
-- Explicit optional migration updates only its bound capability's new ports.
-- It never repairs unrelated permissions or creates/enrolls a login.
DO $$ DECLARE role_name TEXT;owner_name TEXT;sig TEXT;table_name TEXT;BEGIN
 SELECT roles->>'ingest' INTO role_name FROM edda_commander.role_binding WHERE singleton;
 SELECT roles->>'owner' INTO owner_name FROM edda_commander.role_binding WHERE singleton;
 IF role_name IS NOT NULL THEN
  FOREACH sig IN ARRAY ARRAY['advance_receipt(integer)','save_checkpoint(uuid,numeric,numeric,text,bytea,jsonb,integer,integer)','index_artifact(jsonb,jsonb)','receipt_status()','receipt_outcome(uuid)','prepare_receipt(uuid,uuid,jsonb,jsonb)','commit_receipt(uuid,uuid)','abort_receipt(uuid,uuid)','lookup_receipts(jsonb)','lookup_event_sequences(jsonb)'] LOOP EXECUTE format('GRANT EXECUTE ON FUNCTION edda_commander.%s TO %I',sig,role_name);END LOOP;
  -- Renaming preserved old ACLs, so remove only the now-internal old port.
  EXECUTE format('REVOKE ALL ON FUNCTION edda_commander.index_artifact_unchecked(jsonb,jsonb) FROM %I',role_name);
  EXECUTE format('REVOKE ALL ON FUNCTION edda_commander.advance_receipt_unchecked(integer),edda_commander.save_checkpoint_unchecked(uuid,numeric,numeric,text,bytea,jsonb,integer,integer) FROM %I',role_name);
  -- New objects have the migration operator as initial owner. Transfer only
  -- these newly introduced objects; never repair preexisting owner/ACL drift.
  FOREACH table_name IN ARRAY ARRAY['receipt_extent','api_authority','pending_receipt'] LOOP EXECUTE format('ALTER TABLE edda_commander.%I OWNER TO %I',table_name,owner_name);END LOOP;
  FOREACH sig IN ARRAY ARRAY['valid_archive_identity(jsonb)','advance_receipt(integer)','save_checkpoint(uuid,numeric,numeric,text,bytea,jsonb,integer,integer)','require_writer_session()','activate_generation(uuid,uuid)','require_durable_write()','index_artifact(jsonb,jsonb)','receipt_extents_add(jsonb)','bind_api_authority(uuid,uuid,jsonb)','receipt_status()','receipt_outcome(uuid)','prepare_receipt(uuid,uuid,jsonb,jsonb)','commit_receipt(uuid,uuid)','abort_receipt(uuid,uuid)','lookup_receipts(jsonb)','lookup_event_sequences(jsonb)'] LOOP EXECUTE format('ALTER FUNCTION edda_commander.%s OWNER TO %I',sig,owner_name);END LOOP;
 END IF;
END $$;
