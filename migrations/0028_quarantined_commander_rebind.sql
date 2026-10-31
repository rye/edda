-- Explicit offline operator physical rebind. No service grants and no raw copy.
CREATE FUNCTION edda_commander.valid_rebind_intent(p JSONB) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE k TEXT;n NUMERIC;v JSONB;
BEGIN
 IF p IS NULL OR jsonb_typeof(p) IS DISTINCT FROM 'object' OR octet_length(p::text)>16384 OR NOT(p ?& ARRAY['version','operation_id','previous','next','restore_marker_sha256','prefix_sha256','through','state_sha256','indexed_records','raw_bytes','artifacts','archive_bytes','profile_sha256','roles_sha256','generation_count']) OR (p-ARRAY['version','operation_id','previous','next','restore_marker_sha256','prefix_sha256','through','state_sha256','indexed_records','raw_bytes','artifacts','archive_bytes','profile_sha256','roles_sha256','generation_count'])<>'{}'::jsonb OR jsonb_typeof(p->'version') IS DISTINCT FROM 'number' OR p->>'version' IS DISTINCT FROM '1' OR jsonb_typeof(p->'operation_id') IS DISTINCT FROM 'string' OR p->>'operation_id'!~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' OR (p->>'operation_id')::uuid='00000000-0000-0000-0000-000000000000' THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['previous','next'] LOOP
  v:=p->k;
  IF jsonb_typeof(v) IS DISTINCT FROM 'object' OR NOT(v ?& ARRAY['version','profile_id','authority_id','generation_id','filesystem']) OR (v-ARRAY['version','profile_id','authority_id','generation_id','filesystem'])<>'{}'::jsonb OR jsonb_typeof(v->'version') IS DISTINCT FROM 'number' OR v->>'version' IS DISTINCT FROM '1' OR NOT edda_commander.valid_archive_identity(v->'filesystem') THEN RETURN false;END IF;
  IF jsonb_typeof(v->'profile_id') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'authority_id') IS DISTINCT FROM 'string' OR jsonb_typeof(v->'generation_id') IS DISTINCT FROM 'string' OR v->>'profile_id'!~'^[0-9a-f-]{36}$' OR v->>'authority_id'!~'^[0-9a-f-]{36}$' OR v->>'generation_id'!~'^[0-9a-f-]{36}$' OR (v->>'profile_id')::uuid='00000000-0000-0000-0000-000000000000' OR (v->>'authority_id')::uuid='00000000-0000-0000-0000-000000000000' OR (v->>'generation_id')::uuid='00000000-0000-0000-0000-000000000000' THEN RETURN false;END IF;
 END LOOP;
 IF p->'previous'->'profile_id' IS DISTINCT FROM p->'next'->'profile_id' OR p->'previous'->'authority_id'=p->'next'->'authority_id' OR p->'previous'->'generation_id'=p->'next'->'generation_id' THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['restore_marker_sha256','prefix_sha256','state_sha256','profile_sha256','roles_sha256'] LOOP IF jsonb_typeof(p->k) IS DISTINCT FROM 'string' OR p->>k!~'^[0-9a-f]{64}$' THEN RETURN false;END IF;END LOOP;
 IF jsonb_typeof(p->'through') IS DISTINCT FROM 'string' OR p->>'through'!~'^[0-9]{1,20}$' THEN RETURN false;END IF;
 n:=(p->>'through')::numeric;IF n NOT BETWEEN 0 AND 18446744073709551615 OR n::text<>p->>'through' THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['indexed_records','raw_bytes','artifacts','archive_bytes','generation_count'] LOOP IF jsonb_typeof(p->k) IS DISTINCT FROM 'number' OR (p->k)::text!~'^[0-9]{1,13}$' THEN RETURN false;END IF;END LOOP;
 RETURN (p->>'indexed_records')::numeric=n AND (p->>'generation_count')::integer BETWEEN 1 AND 3 AND (p->>'indexed_records')::bigint<=5000000 AND (p->>'raw_bytes')::bigint<=1099511627776 AND (p->>'archive_bytes')::bigint<=1099511627776 AND (p->>'artifacts')::bigint<=1000000;
EXCEPTION WHEN invalid_text_representation OR numeric_value_out_of_range THEN RETURN false;
END $$;
CREATE TABLE edda_commander.physical_rebind (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),intent JSONB NOT NULL CHECK(edda_commander.valid_rebind_intent(intent)),
 state TEXT NOT NULL CHECK(state IN('prepared','applied','verified')),
 prepared_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),applied_at TIMESTAMPTZ,verified_at TIMESTAMPTZ,
 CHECK((state='prepared' AND applied_at IS NULL AND verified_at IS NULL) OR (state='applied' AND applied_at IS NOT NULL AND verified_at IS NULL) OR (state='verified' AND applied_at IS NOT NULL AND verified_at IS NOT NULL))
);
CREATE FUNCTION edda_commander.rebind_assert_operator() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE allowed BOOLEAN;
BEGIN
 SELECT bool_and(r.rolsuper OR pg_has_role(r.oid,'pg_database_owner','MEMBER')) INTO allowed FROM pg_roles r WHERE r.rolname IN(current_user,session_user);
 IF allowed IS DISTINCT FROM true THEN RAISE EXCEPTION 'physical rebind requires current and session operator authority';END IF;
 PERFORM pg_advisory_xact_lock(734781943::int8);PERFORM edda_commander.require_durable_write();
 IF NOT EXISTS(SELECT 1 FROM pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_database WHERE datname=current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid=pg_backend_pid()) THEN RAISE EXCEPTION 'physical rebind requires the exclusive database writer session';END IF;
END $$;
CREATE FUNCTION edda_commander.rebind_authority() RETURNS JSONB
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$ SELECT jsonb_build_object('version',1,'profile_id',profile_id,'authority_id',authority_id,'generation_id',generation_id,'filesystem',filesystem) FROM edda_commander.api_authority WHERE singleton $$;
CREATE FUNCTION edda_commander.rebind_assert_proof(p JSONB,p_applied BOOLEAN) RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE s edda_commander.progress%ROWTYPE;c edda_commander.checkpoint%ROWTYPE;g edda_commander.generation%ROWTYPE;expected JSONB;expected_count INTEGER;
BEGIN
 IF NOT edda_commander.valid_rebind_intent(p) OR p_applied IS NULL THEN RAISE EXCEPTION 'invalid physical rebind proof';END IF;
 expected:=CASE WHEN p_applied THEN p->'next' ELSE p->'previous' END;
 expected_count:=(p->>'generation_count')::integer+CASE WHEN p_applied THEN 1 ELSE 0 END;
 IF edda_commander.rebind_authority() IS DISTINCT FROM expected OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt) THEN RAISE EXCEPTION 'physical rebind authority CAS/pending receipt differs';END IF;
 SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;
 SELECT * INTO STRICT g FROM edda_commander.generation WHERE id=s.active_generation FOR UPDATE;
 SELECT * INTO STRICT c FROM edda_commander.checkpoint WHERE generation_id=g.id FOR UPDATE;
 IF NOT s.bootstrap_complete OR s.profile_id::text<>expected->>'profile_id' OR s.active_generation::text<>expected->>'generation_id' OR g.state<>'active' OR g.parser_version<>1 OR g.reducer_version<>1 OR s.receipt_through::text<>p->>'through' OR s.received_through<>s.receipt_through OR s.highest_sequence<>s.receipt_through OR s.prefix_sha256<>p->>'prefix_sha256' OR c.processed_through<>s.receipt_through OR c.prefix_sha256<>s.prefix_sha256 OR c.state_sha256<>p->>'state_sha256' OR encode(sha256(c.state_bytes),'hex')<>c.state_sha256 OR s.indexed_records<>(p->>'indexed_records')::bigint OR s.indexed_raw_bytes<>(p->>'raw_bytes')::bigint OR s.artifacts<>(p->>'artifacts')::bigint OR s.artifact_bytes<>(p->>'archive_bytes')::bigint THEN RAISE EXCEPTION 'physical rebind prefix/checkpoint/counter proof differs';END IF;
 IF (SELECT encode(sha256(convert_to(configuration::text,'UTF8')),'hex') FROM edda_commander.profile WHERE singleton) IS DISTINCT FROM p->>'profile_sha256' OR (SELECT encode(sha256(convert_to(roles::text,'UTF8')),'hex') FROM edda_commander.role_binding WHERE singleton) IS DISTINCT FROM p->>'roles_sha256' OR (SELECT count(*) FROM edda_commander.generation)<>expected_count THEN RAISE EXCEPTION 'physical rebind immutable profile/roles/generation inventory differs';END IF;
END $$;
CREATE FUNCTION edda_commander.rebind_prepare(p JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE old edda_commander.physical_rebind%ROWTYPE;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 IF NOT edda_commander.valid_rebind_intent(p) THEN RAISE EXCEPTION 'invalid bounded physical rebind intent';END IF;
 SELECT * INTO old FROM edda_commander.physical_rebind WHERE singleton FOR UPDATE;
 IF FOUND AND old.intent=p THEN
  PERFORM edda_commander.rebind_assert_proof(p,old.state<>'prepared');RETURN jsonb_build_object('state',old.state,'operation_id',p->'operation_id');
 END IF;
 IF FOUND AND old.state<>'verified' THEN RAISE EXCEPTION 'another physical rebind is pending';END IF;
 PERFORM edda_commander.rebind_assert_proof(p,false);
 IF (SELECT count(*) FROM edda_commander.generation)>=4 OR EXISTS(SELECT 1 FROM edda_commander.generation WHERE id=(p->'next'->>'generation_id')::uuid) THEN RAISE EXCEPTION 'physical rebind generation capacity/identity conflict';END IF;
 INSERT INTO edda_commander.physical_rebind(singleton,intent,state) VALUES(true,p,'prepared') ON CONFLICT(singleton) DO UPDATE SET intent=EXCLUDED.intent,state='prepared',prepared_at=clock_timestamp(),applied_at=NULL,verified_at=NULL;
 RETURN jsonb_build_object('state','prepared','operation_id',p->'operation_id');
END $$;
CREATE FUNCTION edda_commander.rebind_apply(p_operation UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE r edda_commander.physical_rebind%ROWTYPE;prior UUID;target UUID;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();SELECT * INTO STRICT r FROM edda_commander.physical_rebind WHERE singleton FOR UPDATE;
 IF p_operation IS NULL OR r.intent->>'operation_id'<>p_operation::text THEN RAISE EXCEPTION 'physical rebind operation differs';END IF;
 IF r.state<>'prepared' THEN PERFORM edda_commander.rebind_assert_proof(r.intent,true);RETURN jsonb_build_object('state',r.state,'operation_id',p_operation);END IF;
 PERFORM edda_commander.rebind_assert_proof(r.intent,false);prior:=(r.intent->'previous'->>'generation_id')::uuid;target:=(r.intent->'next'->>'generation_id')::uuid;
 INSERT INTO edda_commander.generation(id,parser_version,reducer_version,state,created_at) SELECT target,parser_version,reducer_version,'building',clock_timestamp() FROM edda_commander.generation WHERE id=prior;
 INSERT INTO edda_commander.checkpoint(generation_id,processed_through,prefix_sha256,state_bytes,state_sha256,confirmed_position,observed_at,received_at_unix,updated_at) SELECT target,processed_through,prefix_sha256,state_bytes,state_sha256,confirmed_position,observed_at,received_at_unix,updated_at FROM edda_commander.checkpoint WHERE generation_id=prior;
 UPDATE edda_commander.generation SET state='retired' WHERE id=prior;UPDATE edda_commander.generation SET state='active' WHERE id=target;
 UPDATE edda_commander.progress SET active_generation=target WHERE singleton;
 UPDATE edda_commander.api_authority SET authority_id=(r.intent->'next'->>'authority_id')::uuid,generation_id=target,filesystem=r.intent->'next'->'filesystem' WHERE singleton;
 UPDATE edda_commander.physical_rebind SET state='applied',applied_at=clock_timestamp() WHERE singleton;
 PERFORM edda_commander.rebind_assert_proof(r.intent,true);
 RETURN jsonb_build_object('state','applied','operation_id',p_operation);
END $$;
CREATE FUNCTION edda_commander.rebind_verify(p_operation UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE r edda_commander.physical_rebind%ROWTYPE;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();SELECT * INTO STRICT r FROM edda_commander.physical_rebind WHERE singleton FOR UPDATE;
 IF p_operation IS NULL OR r.intent->>'operation_id'<>p_operation::text OR r.state='prepared' THEN RAISE EXCEPTION 'physical rebind is not applied';END IF;
 PERFORM edda_commander.rebind_assert_proof(r.intent,true);
 UPDATE edda_commander.physical_rebind SET state='verified',verified_at=coalesce(verified_at,clock_timestamp()) WHERE singleton;
 RETURN jsonb_build_object('state','verified','operation_id',p_operation);
END $$;
-- Ordinary receipt/hash/checkpoint clients cannot run through partial rebind.
CREATE OR REPLACE FUNCTION edda_commander.require_writer_session() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') THEN RAISE EXCEPTION 'physical authority rebind must finish before online work';END IF;
 IF NOT EXISTS(SELECT 1 FROM pg_catalog.pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_catalog.pg_database WHERE datname=current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid=pg_backend_pid()) THEN RAISE EXCEPTION 'commander write requires the active database writer session';END IF;
END $$;
CREATE OR REPLACE VIEW edda_commander.active_context AS
 SELECT p.commander_id,g.id AS generation_id,g.parser_version,g.reducer_version,c.processed_through,s.receipt_through AS received_through,s.highest_sequence,(c.processed_through<s.highest_sequence OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified')) AS transport_gap,c.state_bytes,c.state_sha256
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
CREATE OR REPLACE VIEW edda_commander.active_interest AS
 SELECT p.commander_id,encode(sha256(convert_to('edda-commander-v1:'||p.id::text||':'||g.id::text,'UTF8')),'hex') AS source_generation,c.processed_through AS source_revision,c.confirmed_position,c.observed_at,c.received_at_unix,(c.processed_through<s.highest_sequence OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified')) AS transport_gap
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
CREATE OR REPLACE FUNCTION edda_commander.configuration_status() RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('version',b.version,'profile_id',p.id,'commander_id',p.commander_id,'roles',b.roles,'checkpoint_bounds',p.checkpoint_bounds,'bootstrap_complete',s.bootstrap_complete,'active_generation',s.active_generation,'active_parser_version',g.parser_version,'active_reducer_version',g.reducer_version,'physical_rebind_pending',EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified'))
 FROM edda_commander.role_binding b JOIN edda_commander.profile p ON p.id=b.profile_id LEFT JOIN edda_commander.progress s ON s.profile_id=p.id LEFT JOIN edda_commander.generation g ON g.id=s.active_generation WHERE b.singleton AND p.singleton
$$;
ALTER FUNCTION edda_commander.new_generation(INTEGER,INTEGER) RENAME TO new_generation_unchecked;
CREATE FUNCTION edda_commander.new_generation(p_parser INTEGER,p_reducer INTEGER) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') THEN RAISE EXCEPTION 'physical rebind reserves its generation capacity';END IF;
 RETURN edda_commander.new_generation_unchecked(p_parser,p_reducer);
END $$;
REVOKE ALL ON edda_commander.physical_rebind FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_commander.valid_rebind_intent(jsonb),edda_commander.rebind_assert_operator(),edda_commander.rebind_authority(),edda_commander.rebind_assert_proof(jsonb,boolean),edda_commander.rebind_prepare(jsonb),edda_commander.rebind_apply(uuid),edda_commander.rebind_verify(uuid),edda_commander.new_generation(integer,integer) FROM PUBLIC;
DO $$ DECLARE owner_name TEXT;signature TEXT;BEGIN
 SELECT roles->>'owner' INTO STRICT owner_name FROM edda_commander.role_binding WHERE singleton;
 EXECUTE format('ALTER TABLE edda_commander.physical_rebind OWNER TO %I',owner_name);
 FOREACH signature IN ARRAY ARRAY['valid_rebind_intent(jsonb)','rebind_assert_operator()','rebind_authority()','rebind_assert_proof(jsonb,boolean)','rebind_prepare(jsonb)','rebind_apply(uuid)','rebind_verify(uuid)','new_generation(integer,integer)'] LOOP EXECUTE format('ALTER FUNCTION edda_commander.%s OWNER TO %I',signature,owner_name);END LOOP;
END $$;
