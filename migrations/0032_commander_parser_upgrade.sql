-- Explicit prepared-authority parser transition. No default activation or
-- service grant. Raw content and ordered receipts remain in their sole archive.
CREATE FUNCTION edda_commander.valid_upgrade_intent(p JSONB) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE a JSONB;k TEXT;v JSONB;n NUMERIC;
BEGIN
 IF p IS NULL OR jsonb_typeof(p) IS DISTINCT FROM 'object' OR octet_length(p::text)>16384 OR NOT(p ?& ARRAY['version','operation_id','previous','next','through','prefix_sha256','previous_state_sha256','target_state_sha256','previous_parser','previous_reducer','target_parser','target_reducer','generation_count','profile_sha256','roles_sha256','policy_fence','indexed_records','raw_bytes','artifacts','archive_bytes','sha256']) OR (p-ARRAY['version','operation_id','previous','next','through','prefix_sha256','previous_state_sha256','target_state_sha256','previous_parser','previous_reducer','target_parser','target_reducer','generation_count','profile_sha256','roles_sha256','policy_fence','indexed_records','raw_bytes','artifacts','archive_bytes','sha256'])<>'{}'::jsonb THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['version','previous_parser','previous_reducer','target_parser','target_reducer'] LOOP IF jsonb_typeof(p->k) IS DISTINCT FROM 'number' THEN RETURN false;END IF;END LOOP;
 IF p->>'version'<>'1' OR p->>'previous_parser' NOT IN('1','2') OR p->>'previous_reducer'<>'1' OR p->>'target_parser'<>'2' OR p->>'target_reducer'<>'1' OR jsonb_typeof(p->'operation_id') IS DISTINCT FROM 'string' OR p->>'operation_id'!~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' OR (p->>'operation_id')::uuid='00000000-0000-0000-0000-000000000000' THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['previous','next'] LOOP
  a:=p->k;
  IF jsonb_typeof(a) IS DISTINCT FROM 'object' OR NOT(a ?& ARRAY['version','profile_id','authority_id','generation_id','filesystem']) OR (a-ARRAY['version','profile_id','authority_id','generation_id','filesystem'])<>'{}'::jsonb OR jsonb_typeof(a->'version') IS DISTINCT FROM 'number' OR a->>'version'<>'1' OR NOT edda_commander.valid_archive_identity(a->'filesystem') THEN RETURN false;END IF;
  FOREACH k IN ARRAY ARRAY['profile_id','authority_id','generation_id'] LOOP
   IF jsonb_typeof(a->k) IS DISTINCT FROM 'string' OR a->>k!~'^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$' OR (a->>k)::uuid='00000000-0000-0000-0000-000000000000' THEN RETURN false;END IF;
  END LOOP;
 END LOOP;
 IF p->'previous'->'profile_id' IS DISTINCT FROM p->'next'->'profile_id' OR p->'previous'->'authority_id'=p->'next'->'authority_id' OR p->'previous'->'generation_id'=p->'next'->'generation_id' OR p->'previous'->'filesystem' IS DISTINCT FROM p->'next'->'filesystem' THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['prefix_sha256','previous_state_sha256','target_state_sha256','profile_sha256','roles_sha256','sha256'] LOOP IF jsonb_typeof(p->k) IS DISTINCT FROM 'string' OR p->>k!~'^[0-9a-f]{64}$' THEN RETURN false;END IF;END LOOP;
 IF jsonb_typeof(p->'through') IS DISTINCT FROM 'string' OR p->>'through'!~'^[0-9]{1,20}$' THEN RETURN false;END IF;
 n:=(p->>'through')::numeric;IF n NOT BETWEEN 0 AND 18446744073709551615 OR n::text<>p->>'through' THEN RETURN false;END IF;
 FOREACH k IN ARRAY ARRAY['generation_count','indexed_records','raw_bytes','artifacts','archive_bytes'] LOOP IF jsonb_typeof(p->k) IS DISTINCT FROM 'number' OR (p->k)::text!~'^[0-9]{1,13}$' THEN RETURN false;END IF;END LOOP;
 v:=p->'policy_fence';
 IF jsonb_typeof(v) IS DISTINCT FROM 'object' OR NOT(v ?& ARRAY['revision','sha256']) OR (v-ARRAY['revision','sha256'])<>'{}'::jsonb OR jsonb_typeof(v->'revision') IS DISTINCT FROM 'number' OR (v->'revision')::text!~'^[0-9]{1,19}$' OR (v->>'revision')::numeric>9223372036854775807 OR jsonb_typeof(v->'sha256') IS DISTINCT FROM 'string' OR v->>'sha256'!~'^[0-9a-f]{64}$' THEN RETURN false;END IF;
 RETURN (p->>'generation_count')::integer BETWEEN 2 AND 128 AND (p->>'indexed_records')::numeric=n AND (p->>'indexed_records')::numeric<=5000000 AND (p->>'artifacts')::numeric<=1000000 AND (p->>'raw_bytes')::numeric<=1099511627776 AND (p->>'archive_bytes')::numeric<=1099511627776 AND p->>'sha256'=encode(sha256(convert_to((p-'sha256')::text,'UTF8')),'hex');
EXCEPTION WHEN invalid_text_representation OR numeric_value_out_of_range THEN RETURN false;
END $$;
CREATE FUNCTION edda_commander.authority_append_transition(p_kind TEXT,p_receipt JSONB) RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE p JSONB;old_row RECORD;old_g edda_commander.generation%ROWTYPE;new_g edda_commander.generation%ROWTYPE;old_hash TEXT;new_hash TEXT;op UUID;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 IF p_receipt IS NULL OR jsonb_typeof(p_receipt) IS DISTINCT FROM 'object' OR octet_length(p_receipt::text)>24576 OR p_receipt->>'state' IS DISTINCT FROM 'verified' OR p_kind NOT IN('physical','parser_upgrade') THEN RAISE EXCEPTION 'verified bounded transition receipt required';END IF;
 p:=p_receipt->'intent';
 IF (p_kind='physical' AND NOT edda_commander.valid_rebind_intent(p)) OR (p_kind='parser_upgrade' AND NOT edda_commander.valid_upgrade_intent(p)) THEN RAISE EXCEPTION 'transition receipt intent differs';END IF;
 op:=(p->>'operation_id')::uuid;SELECT * INTO old_row FROM edda_commander.authority_transition WHERE operation_id=op;
 IF FOUND THEN IF old_row.kind<>p_kind OR old_row.receipt IS DISTINCT FROM p_receipt THEN RAISE EXCEPTION 'transition receipt retry conflict';END IF;RETURN;END IF;
 SELECT * INTO STRICT old_g FROM edda_commander.generation WHERE id=(p->'previous'->>'generation_id')::uuid;
 SELECT * INTO STRICT new_g FROM edda_commander.generation WHERE id=(p->'next'->>'generation_id')::uuid;
 old_hash:=CASE WHEN p_kind='physical' THEN p->>'state_sha256' ELSE p->>'previous_state_sha256' END;
 new_hash:=CASE WHEN p_kind='physical' THEN p->>'state_sha256' ELSE p->>'target_state_sha256' END;
 IF old_g.state<>'retired' OR new_g.state<>'active' OR NOT EXISTS(SELECT 1 FROM edda_commander.checkpoint WHERE generation_id=old_g.id AND processed_through=(p->>'through')::numeric AND prefix_sha256=p->>'prefix_sha256' AND state_sha256=old_hash) OR NOT EXISTS(SELECT 1 FROM edda_commander.checkpoint WHERE generation_id=new_g.id AND processed_through>=(p->>'through')::numeric AND (processed_through>(p->>'through')::numeric OR (prefix_sha256=p->>'prefix_sha256' AND state_sha256=new_hash))) THEN RAISE EXCEPTION 'transition immutable generation/checkpoint proof differs';END IF;
 INSERT INTO edda_commander.authority_transition(ordinal,operation_id,kind,previous,next,previous_generation,next_generation,through,prefix_sha256,previous_state_sha256,target_state_sha256,previous_parser,previous_reducer,target_parser,target_reducer,receipt,receipt_sha256)
 VALUES((SELECT count(*)+1 FROM edda_commander.authority_transition),op,p_kind,p->'previous',p->'next',old_g.id,new_g.id,(p->>'through')::numeric,p->>'prefix_sha256',old_hash,new_hash,old_g.parser_version,old_g.reducer_version,new_g.parser_version,new_g.reducer_version,p_receipt,encode(sha256(convert_to(p_receipt::text,'UTF8')),'hex'));
END $$;
CREATE TABLE edda_commander.parser_upgrade (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),intent JSONB NOT NULL CHECK(edda_commander.valid_upgrade_intent(intent)),
 state TEXT NOT NULL CHECK(state IN('prepared','applied','verified')),
 prepared_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp(),applied_at TIMESTAMPTZ,verified_at TIMESTAMPTZ,
 CHECK((state='prepared' AND applied_at IS NULL AND verified_at IS NULL) OR (state='applied' AND applied_at IS NOT NULL AND verified_at IS NULL) OR (state='verified' AND applied_at IS NOT NULL AND verified_at IS NOT NULL))
);
CREATE TABLE edda_commander.authority_anchor(singleton BOOLEAN PRIMARY KEY CHECK(singleton),authority JSONB NOT NULL CHECK(jsonb_typeof(authority)='object' AND octet_length(authority::text)<=4096),installed_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp());
CREATE TABLE edda_commander.authority_transition(
 ordinal INTEGER PRIMARY KEY CHECK(ordinal BETWEEN 1 AND 127),operation_id UUID NOT NULL UNIQUE,
 kind TEXT NOT NULL CHECK(kind IN('physical','parser_upgrade')),previous JSONB NOT NULL CHECK(jsonb_typeof(previous)='object' AND octet_length(previous::text)<=4096),next JSONB NOT NULL CHECK(jsonb_typeof(next)='object' AND octet_length(next::text)<=4096),
 previous_generation UUID NOT NULL REFERENCES edda_commander.generation(id),next_generation UUID NOT NULL UNIQUE REFERENCES edda_commander.generation(id),
 through NUMERIC(20,0) NOT NULL CHECK(through BETWEEN 0 AND 18446744073709551615),prefix_sha256 TEXT NOT NULL CHECK(prefix_sha256~'^[0-9a-f]{64}$'),
 previous_state_sha256 TEXT NOT NULL CHECK(previous_state_sha256~'^[0-9a-f]{64}$'),target_state_sha256 TEXT NOT NULL CHECK(target_state_sha256~'^[0-9a-f]{64}$'),
 previous_parser INTEGER NOT NULL CHECK(previous_parser IN(1,2)),previous_reducer INTEGER NOT NULL CHECK(previous_reducer=1),target_parser INTEGER NOT NULL CHECK(target_parser IN(1,2)),target_reducer INTEGER NOT NULL CHECK(target_reducer=1),
 receipt JSONB NOT NULL CHECK(jsonb_typeof(receipt)='object' AND octet_length(receipt::text)<=24576),receipt_sha256 TEXT NOT NULL CHECK(receipt_sha256~'^[0-9a-f]{64}$'),recorded_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE FUNCTION edda_commander.authority_history_no_rewrite() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$ BEGIN RAISE EXCEPTION 'authority transition proofs are immutable';END $$;
CREATE TRIGGER authority_anchor_immutable BEFORE UPDATE OR DELETE ON edda_commander.authority_anchor FOR EACH ROW EXECUTE FUNCTION edda_commander.authority_history_no_rewrite();
CREATE TRIGGER authority_history_immutable BEFORE UPDATE OR DELETE ON edda_commander.authority_transition FOR EACH ROW EXECUTE FUNCTION edda_commander.authority_history_no_rewrite();
CREATE FUNCTION edda_commander.authority_history_insert() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE tip JSONB;n INTEGER;limit_rows INTEGER;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 SELECT count(*) INTO n FROM edda_commander.authority_transition;SELECT metadata_limit-1 INTO STRICT limit_rows FROM edda_commander.generation_policy WHERE singleton;
 SELECT a.next INTO tip FROM edda_commander.authority_transition a ORDER BY ordinal DESC LIMIT 1;
 IF tip IS NULL THEN SELECT authority INTO STRICT tip FROM edda_commander.authority_anchor WHERE singleton;END IF;
 IF NEW.ordinal<>n+1 OR n>=limit_rows OR NEW.previous IS DISTINCT FROM tip OR NEW.next IS DISTINCT FROM edda_commander.rebind_authority() OR NEW.previous_generation::text IS DISTINCT FROM NEW.previous->>'generation_id' OR NEW.next_generation::text IS DISTINCT FROM NEW.next->>'generation_id' OR NEW.previous->'profile_id' IS DISTINCT FROM NEW.next->'profile_id' OR NEW.previous->'authority_id'=NEW.next->'authority_id' OR NEW.previous_generation=NEW.next_generation OR NEW.receipt_sha256<>encode(sha256(convert_to(NEW.receipt::text,'UTF8')),'hex') THEN RAISE EXCEPTION 'authority history chain/identity/capacity proof differs';END IF;
 IF NEW.prefix_sha256 IS DISTINCT FROM (CASE WHEN NEW.through=0 THEN repeat('0',64) ELSE (SELECT prefix_sha256 FROM edda_commander.raw_index WHERE source_sequence=NEW.through) END) THEN RAISE EXCEPTION 'authority history raw prefix differs';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER authority_history_insert_guard BEFORE INSERT ON edda_commander.authority_transition FOR EACH ROW EXECUTE FUNCTION edda_commander.authority_history_insert();
CREATE FUNCTION edda_commander.parser_upgrade_assert_proof(p JSONB,p_applied BOOLEAN) RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE old_g edda_commander.generation%ROWTYPE;new_g edda_commander.generation%ROWTYPE;old_c edda_commander.checkpoint%ROWTYPE;new_c edda_commander.checkpoint%ROWTYPE;s edda_commander.progress%ROWTYPE;policy JSONB;expected JSONB;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 IF p_applied IS NULL OR NOT edda_commander.valid_upgrade_intent(p) THEN RAISE EXCEPTION 'invalid frozen parser upgrade';END IF;
 IF EXISTS(SELECT 1 FROM edda_commander.pending_receipt) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') THEN RAISE EXCEPTION 'parser upgrade refuses pending receipt or physical rebind';END IF;
 expected:=CASE WHEN p_applied THEN p->'next' ELSE p->'previous' END;
 IF edda_commander.rebind_authority() IS DISTINCT FROM expected THEN RAISE EXCEPTION 'parser upgrade authority CAS changed';END IF;
 SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;
 SELECT * INTO STRICT old_g FROM edda_commander.generation WHERE id=(p->'previous'->>'generation_id')::uuid FOR UPDATE;
 SELECT * INTO STRICT new_g FROM edda_commander.generation WHERE id=(p->'next'->>'generation_id')::uuid FOR UPDATE;
 SELECT * INTO STRICT old_c FROM edda_commander.checkpoint WHERE generation_id=old_g.id FOR UPDATE;
 SELECT * INTO STRICT new_c FROM edda_commander.checkpoint WHERE generation_id=new_g.id FOR UPDATE;
 IF NOT s.bootstrap_complete OR s.active_generation::text<>expected->>'generation_id' OR s.receipt_through::text<>p->>'through' OR s.receipt_through<>s.received_through OR s.receipt_through<>s.highest_sequence OR s.prefix_sha256<>p->>'prefix_sha256' OR s.indexed_records<>(p->>'indexed_records')::bigint OR s.indexed_raw_bytes<>(p->>'raw_bytes')::bigint OR s.artifacts<>(p->>'artifacts')::bigint OR s.artifact_bytes<>(p->>'archive_bytes')::bigint OR old_g.state<>(CASE WHEN p_applied THEN 'retired' ELSE 'active' END) OR new_g.state<>(CASE WHEN p_applied THEN 'active' ELSE 'building' END) OR old_g.parser_version<>(p->>'previous_parser')::integer OR old_g.reducer_version<>1 OR new_g.parser_version<>2 OR new_g.reducer_version<>1 THEN RAISE EXCEPTION 'parser upgrade generation/receipt/version proof differs';END IF;
 IF old_c.payload_state<>'resident' OR new_c.payload_state<>'resident' OR old_c.state_bytes IS NULL OR new_c.state_bytes IS NULL OR old_c.processed_through<>s.receipt_through OR new_c.processed_through<>s.receipt_through OR old_c.prefix_sha256<>s.prefix_sha256 OR new_c.prefix_sha256<>s.prefix_sha256 OR old_c.state_sha256<>p->>'previous_state_sha256' OR new_c.state_sha256<>p->>'target_state_sha256' OR old_c.state_sha256<>encode(sha256(old_c.state_bytes),'hex') OR new_c.state_sha256<>encode(sha256(new_c.state_bytes),'hex') OR old_c.state_bytes_length<>octet_length(old_c.state_bytes) OR new_c.state_bytes_length<>octet_length(new_c.state_bytes) THEN RAISE EXCEPTION 'parser upgrade checkpoint proof differs';END IF;
 policy:=edda_commander.generation_policy();
 IF p->'policy_fence' IS DISTINCT FROM jsonb_build_object('revision',policy->'revision','sha256',policy->'sha256') OR (SELECT count(*) FROM edda_commander.generation)<>(p->>'generation_count')::integer OR (SELECT encode(sha256(convert_to(configuration::text,'UTF8')),'hex') FROM edda_commander.profile WHERE singleton) IS DISTINCT FROM p->>'profile_sha256' OR (SELECT encode(sha256(convert_to(roles::text,'UTF8')),'hex') FROM edda_commander.role_binding WHERE singleton) IS DISTINCT FROM p->>'roles_sha256' THEN RAISE EXCEPTION 'parser upgrade immutable policy/profile/history proof differs';END IF;
END $$;
CREATE FUNCTION edda_commander.parser_upgrade_plan(p_generation UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE body JSONB;old_g edda_commander.generation%ROWTYPE;new_g edda_commander.generation%ROWTYPE;old_c edda_commander.checkpoint%ROWTYPE;new_c edda_commander.checkpoint%ROWTYPE;s edda_commander.progress%ROWTYPE;old_a JSONB;policy JSONB;
BEGIN
 PERFORM edda_commander.generation_assert_operator();
 IF EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') THEN RAISE EXCEPTION 'another parser upgrade is pending';END IF;
 SELECT * INTO STRICT s FROM edda_commander.progress WHERE singleton FOR UPDATE;SELECT * INTO STRICT old_g FROM edda_commander.generation WHERE id=s.active_generation;SELECT * INTO STRICT new_g FROM edda_commander.generation WHERE id=p_generation;SELECT * INTO STRICT old_c FROM edda_commander.checkpoint WHERE generation_id=old_g.id;SELECT * INTO STRICT new_c FROM edda_commander.checkpoint WHERE generation_id=new_g.id;
 old_a:=edda_commander.rebind_authority();policy:=edda_commander.generation_policy();
 body:=jsonb_build_object('version',1,'operation_id',gen_random_uuid(),'previous',old_a,'next',old_a||jsonb_build_object('authority_id',gen_random_uuid(),'generation_id',p_generation),'through',s.receipt_through::text,'prefix_sha256',s.prefix_sha256,'previous_state_sha256',old_c.state_sha256,'target_state_sha256',new_c.state_sha256,'previous_parser',old_g.parser_version,'previous_reducer',old_g.reducer_version,'target_parser',new_g.parser_version,'target_reducer',new_g.reducer_version,'generation_count',(SELECT count(*) FROM edda_commander.generation),'profile_sha256',(SELECT encode(sha256(convert_to(configuration::text,'UTF8')),'hex') FROM edda_commander.profile WHERE singleton),'roles_sha256',(SELECT encode(sha256(convert_to(roles::text,'UTF8')),'hex') FROM edda_commander.role_binding WHERE singleton),'policy_fence',jsonb_build_object('revision',policy->'revision','sha256',policy->'sha256'),'indexed_records',s.indexed_records,'raw_bytes',s.indexed_raw_bytes,'artifacts',s.artifacts,'archive_bytes',s.artifact_bytes);
 body:=body||jsonb_build_object('sha256',encode(sha256(convert_to(body::text,'UTF8')),'hex'));PERFORM edda_commander.parser_upgrade_assert_proof(body,false);RETURN body;
END $$;
CREATE FUNCTION edda_commander.parser_upgrade_prepare(p JSONB) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE r edda_commander.parser_upgrade%ROWTYPE;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();IF NOT edda_commander.valid_upgrade_intent(p) THEN RAISE EXCEPTION 'invalid frozen parser upgrade';END IF;
 SELECT * INTO r FROM edda_commander.parser_upgrade WHERE singleton FOR UPDATE;
 IF FOUND AND r.intent=p THEN PERFORM edda_commander.parser_upgrade_assert_proof(p,r.state<>'prepared');RETURN jsonb_build_object('state',r.state);END IF;
 IF FOUND AND r.state<>'verified' THEN RAISE EXCEPTION 'another parser upgrade is pending';END IF;
 PERFORM edda_commander.parser_upgrade_assert_proof(p,false);
 INSERT INTO edda_commander.parser_upgrade(singleton,intent,state) VALUES(true,p,'prepared') ON CONFLICT(singleton) DO UPDATE SET intent=EXCLUDED.intent,state='prepared',prepared_at=clock_timestamp(),applied_at=NULL,verified_at=NULL;
 RETURN jsonb_build_object('state','prepared');
END $$;
CREATE FUNCTION edda_commander.parser_upgrade_apply(p_operation UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET lock_timeout='500ms' AS $$
DECLARE r edda_commander.parser_upgrade%ROWTYPE;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();SELECT * INTO STRICT r FROM edda_commander.parser_upgrade WHERE singleton FOR UPDATE;
 IF r.intent->>'operation_id' IS DISTINCT FROM p_operation::text THEN RAISE EXCEPTION 'parser upgrade operation changed';END IF;
 IF r.state<>'prepared' THEN PERFORM edda_commander.parser_upgrade_assert_proof(r.intent,true);RETURN jsonb_build_object('state',r.state);END IF;
 PERFORM edda_commander.parser_upgrade_assert_proof(r.intent,false);
 UPDATE edda_commander.generation SET state='retired' WHERE id=(r.intent->'previous'->>'generation_id')::uuid;
 UPDATE edda_commander.generation SET state='active' WHERE id=(r.intent->'next'->>'generation_id')::uuid;
 UPDATE edda_commander.progress SET active_generation=(r.intent->'next'->>'generation_id')::uuid WHERE singleton;
 UPDATE edda_commander.api_authority SET authority_id=(r.intent->'next'->>'authority_id')::uuid,generation_id=(r.intent->'next'->>'generation_id')::uuid WHERE singleton;
 UPDATE edda_commander.parser_upgrade SET state='applied',applied_at=clock_timestamp() WHERE singleton;
 RETURN jsonb_build_object('state','applied');
END $$;
CREATE FUNCTION edda_commander.parser_upgrade_verify(p_operation UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET TimeZone='UTC' SET lock_timeout='500ms' AS $$
DECLARE r edda_commander.parser_upgrade%ROWTYPE;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();SELECT * INTO STRICT r FROM edda_commander.parser_upgrade WHERE singleton FOR UPDATE;
 IF r.intent->>'operation_id' IS DISTINCT FROM p_operation::text OR r.state='prepared' THEN RAISE EXCEPTION 'parser upgrade is not applied';END IF;
 PERFORM edda_commander.parser_upgrade_assert_proof(r.intent,true);
 UPDATE edda_commander.parser_upgrade SET state='verified',verified_at=coalesce(verified_at,clock_timestamp()) WHERE singleton RETURNING * INTO r;
 PERFORM edda_commander.authority_append_transition('parser_upgrade',to_jsonb(r));
 RETURN jsonb_build_object('state','verified');
END $$;
CREATE FUNCTION edda_commander.authority_history_ready() RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT coalesce((SELECT a.next FROM edda_commander.authority_transition a ORDER BY ordinal DESC LIMIT 1),(SELECT authority FROM edda_commander.authority_anchor WHERE singleton)) IS NOT DISTINCT FROM edda_commander.rebind_authority()
$$;
CREATE FUNCTION edda_commander.generation_operational_reference(p_generation UUID) RETURNS BOOLEAN
LANGUAGE sql STABLE SET search_path=pg_catalog,pg_temp AS $$
 SELECT EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE (state<>'verified' OR intent->'next'=edda_commander.rebind_authority()) AND (intent->'previous'->>'generation_id'=p_generation::text OR intent->'next'->>'generation_id'=p_generation::text))
 OR EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE (state<>'verified' OR intent->'next'=edda_commander.rebind_authority()) AND (intent->'previous'->>'generation_id'=p_generation::text OR intent->'next'->>'generation_id'=p_generation::text))
$$;
CREATE OR REPLACE FUNCTION edda_commander.generation_assert_operator() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 PERFORM edda_commander.rebind_assert_operator();
 IF EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') OR EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') OR NOT edda_commander.authority_history_ready() THEN RAISE EXCEPTION 'generation lifecycle refuses unfinished authority transition';END IF;
END $$;
CREATE FUNCTION edda_commander.checkpoint_upgrade_fence() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') THEN RAISE EXCEPTION 'frozen parser upgrade prevents checkpoint mutation';END IF;
 RETURN NEW;
END $$;
CREATE TRIGGER checkpoint_upgrade_frozen BEFORE INSERT OR UPDATE ON edda_commander.checkpoint FOR EACH ROW EXECUTE FUNCTION edda_commander.checkpoint_upgrade_fence();
CREATE OR REPLACE FUNCTION edda_commander.require_writer_session() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF NOT EXISTS(SELECT 1 FROM pg_locks l WHERE l.locktype='advisory' AND l.database=(SELECT oid FROM pg_database WHERE datname=current_database()) AND l.classid=0 AND l.objid=734781944 AND l.objsubid=1 AND l.mode='ExclusiveLock' AND l.granted AND l.pid=pg_backend_pid()) THEN RAISE EXCEPTION 'commander write requires the active database writer session';END IF;
 IF EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') OR EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') OR NOT edda_commander.authority_history_ready() THEN RAISE EXCEPTION 'authority transition must finish before journal work';END IF;
END $$;
-- Explicit32 extends only the supported parser pair in the existing closed
-- signatures. Exact-match guards refuse an unexpected prior implementation.
DO $$ DECLARE definition TEXT;old_fragment TEXT;new_fragment TEXT;BEGIN
 definition:=pg_get_functiondef('edda_commander.bind_api_authority(uuid,uuid,jsonb)'::regprocedure);
 old_fragment:='g.parser_version=1 AND g.reducer_version=1';new_fragment:='g.parser_version IN(1,2) AND g.reducer_version=1';
 IF (length(definition)-length(replace(definition,old_fragment,'')))/length(old_fragment)<>1 THEN RAISE EXCEPTION 'unsupported existing API parser guard';END IF;
 EXECUTE replace(definition,old_fragment,new_fragment);
 definition:=pg_get_functiondef('edda_commander.rebind_assert_proof_legacy28(jsonb,boolean)'::regprocedure);
 old_fragment:='g.parser_version<>1 OR g.reducer_version<>1';new_fragment:='g.parser_version NOT IN(1,2) OR g.reducer_version<>1';
 IF (length(definition)-length(replace(definition,old_fragment,'')))/length(old_fragment)<>1 THEN RAISE EXCEPTION 'unsupported existing physical parser guard';END IF;
 EXECUTE replace(definition,old_fragment,new_fragment);
 definition:=pg_get_functiondef('edda_commander.rebind_prepare(jsonb)'::regprocedure);
 old_fragment:='PERFORM edda_commander.rebind_assert_operator();';new_fragment:=old_fragment||' IF EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>''verified'') THEN RAISE EXCEPTION ''parser upgrade prevents physical rebind'';END IF;';
 IF (length(definition)-length(replace(definition,old_fragment,'')))/length(old_fragment)<>1 THEN RAISE EXCEPTION 'unsupported existing physical preparation guard';END IF;
 EXECUTE replace(definition,old_fragment,new_fragment);
END $$;
CREATE OR REPLACE VIEW edda_commander.active_context AS
 SELECT p.commander_id,g.id AS generation_id,g.parser_version,g.reducer_version,c.processed_through,s.receipt_through AS received_through,s.highest_sequence,(c.processed_through<s.highest_sequence OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') OR EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') OR coalesce((SELECT t.next FROM edda_commander.authority_transition t ORDER BY ordinal DESC LIMIT 1),(SELECT authority FROM edda_commander.authority_anchor WHERE singleton)) IS DISTINCT FROM (SELECT jsonb_build_object('version',1,'profile_id',a.profile_id,'authority_id',a.authority_id,'generation_id',a.generation_id,'filesystem',a.filesystem) FROM edda_commander.api_authority a WHERE singleton)) AS transport_gap,c.state_bytes,c.state_sha256
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
CREATE OR REPLACE VIEW edda_commander.active_interest AS
 SELECT p.commander_id,encode(sha256(convert_to('edda-commander-v1:'||p.id::text||':'||g.id::text,'UTF8')),'hex') AS source_generation,c.processed_through AS source_revision,c.confirmed_position,c.observed_at,c.received_at_unix,(c.processed_through<s.highest_sequence OR EXISTS(SELECT 1 FROM edda_commander.pending_receipt) OR EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified') OR EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') OR coalesce((SELECT t.next FROM edda_commander.authority_transition t ORDER BY ordinal DESC LIMIT 1),(SELECT authority FROM edda_commander.authority_anchor WHERE singleton)) IS DISTINCT FROM (SELECT jsonb_build_object('version',1,'profile_id',a.profile_id,'authority_id',a.authority_id,'generation_id',a.generation_id,'filesystem',a.filesystem) FROM edda_commander.api_authority a WHERE singleton)) AS transport_gap
 FROM edda_commander.profile p JOIN edda_commander.progress s ON s.profile_id=p.id JOIN edda_commander.generation g ON g.id=s.active_generation AND g.state='active' JOIN edda_commander.checkpoint c ON c.generation_id=g.id WHERE p.singleton;
CREATE OR REPLACE FUNCTION edda_commander.configuration_status() RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('version',b.version,'profile_id',p.id,'commander_id',p.commander_id,'roles',b.roles,'checkpoint_bounds',p.checkpoint_bounds,'bootstrap_complete',s.bootstrap_complete,'active_generation',s.active_generation,'active_parser_version',g.parser_version,'active_reducer_version',g.reducer_version,'physical_rebind_pending',EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE state<>'verified'),'authority_upgrade_pending',EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') OR NOT edda_commander.authority_history_ready())
 FROM edda_commander.role_binding b JOIN edda_commander.profile p ON p.id=b.profile_id LEFT JOIN edda_commander.progress s ON s.profile_id=p.id LEFT JOIN edda_commander.generation g ON g.id=s.active_generation WHERE b.singleton AND p.singleton
$$;
CREATE OR REPLACE FUNCTION edda_commander.receipt_status() RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('authority_id',a.authority_id,'profile_id',s.profile_id,'generation_id',s.active_generation,'filesystem',a.filesystem,'receipt_through',s.receipt_through::text,'hashed_through',s.received_through::text,'highest_sequence',s.highest_sequence::text,'processed_through',coalesce(c.processed_through,0)::text,'pending',CASE WHEN q.token IS NULL THEN NULL ELSE jsonb_build_object('token',q.token,'artifact',q.artifact,'records',q.records) END,'authority_upgrade_pending',EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') OR NOT edda_commander.authority_history_ready())
 FROM edda_commander.progress s LEFT JOIN edda_commander.api_authority a ON a.singleton LEFT JOIN edda_commander.pending_receipt q ON q.singleton LEFT JOIN edda_commander.checkpoint c ON c.generation_id=s.active_generation WHERE s.singleton
$$;
REVOKE ALL ON edda_commander.parser_upgrade,edda_commander.authority_anchor,edda_commander.authority_transition FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_commander.valid_upgrade_intent(jsonb),edda_commander.authority_append_transition(text,jsonb),edda_commander.authority_history_no_rewrite(),edda_commander.authority_history_insert(),edda_commander.parser_upgrade_assert_proof(jsonb,boolean),edda_commander.parser_upgrade_plan(uuid),edda_commander.parser_upgrade_prepare(jsonb),edda_commander.parser_upgrade_apply(uuid),edda_commander.parser_upgrade_verify(uuid),edda_commander.authority_history_ready(),edda_commander.generation_operational_reference(uuid),edda_commander.checkpoint_upgrade_fence() FROM PUBLIC;
DO $$ DECLARE owner_name TEXT;signature TEXT;BEGIN
 SELECT roles->>'owner' INTO STRICT owner_name FROM edda_commander.role_binding WHERE singleton;
 EXECUTE format('ALTER TABLE edda_commander.parser_upgrade OWNER TO %I',owner_name);EXECUTE format('ALTER TABLE edda_commander.authority_anchor OWNER TO %I',owner_name);EXECUTE format('ALTER TABLE edda_commander.authority_transition OWNER TO %I',owner_name);
 FOREACH signature IN ARRAY ARRAY['valid_upgrade_intent(jsonb)','authority_append_transition(text,jsonb)','authority_history_no_rewrite()','authority_history_insert()','parser_upgrade_assert_proof(jsonb,boolean)','parser_upgrade_plan(uuid)','parser_upgrade_prepare(jsonb)','parser_upgrade_apply(uuid)','parser_upgrade_verify(uuid)','authority_history_ready()','generation_operational_reference(uuid)','checkpoint_upgrade_fence()'] LOOP EXECUTE format('ALTER FUNCTION edda_commander.%s OWNER TO %I',signature,owner_name);END LOOP;
END $$;
-- Capture the previously retained verified28 receipt into the initial chain;
-- its previous checkpoint is already immutable, and its target may be ahead.
DO $$ DECLARE r edda_commander.physical_rebind%ROWTYPE;BEGIN
 SELECT * INTO r FROM edda_commander.physical_rebind WHERE singleton;
 IF FOUND THEN
  IF r.state<>'verified' OR r.intent->'next' IS DISTINCT FROM edda_commander.rebind_authority() THEN RAISE EXCEPTION 'existing physical transition is not a complete current authority';END IF;
  INSERT INTO edda_commander.authority_anchor(singleton,authority) VALUES(true,r.intent->'previous');
  PERFORM edda_commander.authority_append_transition('physical',to_jsonb(r));
 ELSE INSERT INTO edda_commander.authority_anchor(singleton,authority) VALUES(true,edda_commander.rebind_authority());END IF;
END $$;
CREATE OR REPLACE FUNCTION edda_commander.rebind_verify(p_operation UUID) RETURNS JSONB
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp SET TimeZone='UTC' SET lock_timeout='500ms' AS $$
DECLARE r edda_commander.physical_rebind%ROWTYPE;
BEGIN
 PERFORM edda_commander.rebind_assert_operator();SELECT * INTO STRICT r FROM edda_commander.physical_rebind WHERE singleton FOR UPDATE;
 IF r.intent->>'operation_id' IS DISTINCT FROM p_operation::text OR r.state='prepared' THEN RAISE EXCEPTION 'physical rebind is not applied';END IF;
 PERFORM edda_commander.rebind_assert_proof(r.intent,true);
 UPDATE edda_commander.physical_rebind SET state='verified',verified_at=coalesce(verified_at,clock_timestamp()) WHERE singleton RETURNING * INTO r;
 PERFORM edda_commander.authority_append_transition('physical',to_jsonb(r));RETURN jsonb_build_object('state','verified');
END $$;
CREATE OR REPLACE FUNCTION edda_commander.generation_require_capacity() RETURNS VOID
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE p JSONB;u JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF EXISTS(SELECT 1 FROM edda_commander.parser_upgrade WHERE state<>'verified') THEN RAISE EXCEPTION 'parser upgrade reserves its generation history';END IF;
 p:=edda_commander.generation_policy();u:=edda_commander.generation_usage();
 IF (u->>'total_metadata')::integer>=(p->>'metadata_limit')::integer OR (u->>'resident_generations')::integer>=(p->>'resident_limit')::integer THEN RAISE EXCEPTION 'generation resident/metadata capacity reached';END IF;
END $$;
CREATE OR REPLACE FUNCTION edda_commander.generation_validate_transition() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF (NEW.id,NEW.parser_version,NEW.reducer_version,NEW.created_at) IS DISTINCT FROM (OLD.id,OLD.parser_version,OLD.reducer_version,OLD.created_at) OR (OLD.state IN('retired','aborted') AND NEW.state<>OLD.state) OR (OLD.state='active' AND NEW.state NOT IN('active','retired')) OR (OLD.state='building' AND NEW.state NOT IN('building','active','aborted')) THEN RAISE EXCEPTION 'generation identity/version or terminal state is immutable';END IF;
 IF NEW.state='aborted' AND OLD.state='building' THEN
  PERFORM edda_commander.generation_assert_operator();
  IF EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=NEW.id) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=NEW.id) OR edda_commander.generation_operational_reference(NEW.id) THEN RAISE EXCEPTION 'active or referenced generation cannot be aborted';END IF;
 END IF;
 IF NEW.state='active' AND NOT EXISTS(SELECT 1 FROM edda_commander.checkpoint WHERE generation_id=NEW.id AND payload_state='resident' AND state_bytes IS NOT NULL) THEN RAISE EXCEPTION 'active generation requires a resident checkpoint';END IF;
 RETURN NEW;
END $$;
CREATE OR REPLACE FUNCTION edda_commander.checkpoint_payload_transition() RETURNS TRIGGER
LANGUAGE plpgsql SET search_path=pg_catalog,pg_temp AS $$
DECLARE state TEXT;u JSONB;p JSONB;
BEGIN
 PERFORM pg_advisory_xact_lock(734781943::int8);
 IF TG_OP='UPDATE' AND NEW.generation_id IS DISTINCT FROM OLD.generation_id THEN RAISE EXCEPTION 'checkpoint identity cannot be moved';END IF;
 SELECT g.state INTO STRICT state FROM edda_commander.generation g WHERE g.id=NEW.generation_id;
 IF NEW.payload_state IN('pruned','aborted') THEN
  IF NEW.payload_state='aborted' THEN PERFORM edda_commander.generation_assert_operator();END IF;
  IF TG_OP<>'UPDATE' OR (NEW.payload_state='pruned' AND state<>'retired') OR (NEW.payload_state='aborted' AND state<>'aborted') OR OLD.payload_state NOT IN('resident',NEW.payload_state) OR NEW.state_bytes IS NOT NULL OR EXISTS(SELECT 1 FROM edda_commander.progress WHERE active_generation=NEW.generation_id) OR EXISTS(SELECT 1 FROM edda_commander.api_authority WHERE generation_id=NEW.generation_id) OR edda_commander.generation_operational_reference(NEW.generation_id) THEN RAISE EXCEPTION 'checkpoint payload is protected or terminal state differs';END IF;
  IF (NEW.generation_id,NEW.processed_through,NEW.prefix_sha256,NEW.state_sha256,NEW.confirmed_position,NEW.observed_at,NEW.received_at_unix,NEW.updated_at,NEW.state_bytes_length) IS DISTINCT FROM (OLD.generation_id,OLD.processed_through,OLD.prefix_sha256,OLD.state_sha256,OLD.confirmed_position,OLD.observed_at,OLD.received_at_unix,OLD.updated_at,OLD.state_bytes_length) THEN RAISE EXCEPTION 'discarding derived payload cannot alter checkpoint metadata';END IF;
 ELSE
  IF state='aborted' OR NEW.state_bytes IS NULL OR (TG_OP='UPDATE' AND OLD.payload_state IN('pruned','aborted')) THEN RAISE EXCEPTION 'terminal identities are not reusable builds';END IF;
  IF TG_OP='UPDATE' AND state='retired' AND NEW IS DISTINCT FROM OLD THEN RAISE EXCEPTION 'retired checkpoint state cannot be rewritten';END IF;
  NEW.state_bytes_length:=octet_length(NEW.state_bytes);
  IF TG_OP='INSERT' AND state='retired' THEN p:=edda_commander.generation_policy();u:=edda_commander.generation_usage();IF (u->>'resident_generations')::integer>=(p->>'resident_limit')::integer THEN RAISE EXCEPTION 'resident checkpoint capacity reached';END IF;END IF;
 END IF;
 RETURN NEW;
END $$;
-- These closed, owned functions retain all existing validation and ACLs. Only
-- their old unconditional physical-singleton pin predicate changes: archived
-- ledger edges are proofs, while current/pending operational edges pin payload.
DO $$ DECLARE signature TEXT;definition TEXT;old_predicate TEXT;replacement TEXT;BEGIN
 FOREACH signature IN ARRAY ARRAY['generation_plan_inner(jsonb,boolean)','generation_abort_plan_inner(jsonb,boolean)'] LOOP
  definition:=pg_get_functiondef(('edda_commander.'||signature)::regprocedure);
  old_predicate:='EXISTS(SELECT 1 FROM edda_commander.physical_rebind WHERE intent->''previous''->>''generation_id''=g.id::text OR intent->''next''->>''generation_id''=g.id::text)';
  replacement:='edda_commander.generation_operational_reference(g.id)';
  IF (length(definition)-length(replace(definition,old_predicate,'')))/length(old_predicate)<>1 THEN RAISE EXCEPTION 'unsupported generation reference predicate during explicit32 migration';END IF;
  EXECUTE replace(definition,old_predicate,replacement);
 END LOOP;
END $$;
