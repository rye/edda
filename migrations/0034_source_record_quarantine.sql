-- Owners: catalog prepared-format/coverage boundary; ingestion immutable source availability.
-- New format3 carries verified EOF with explicit semantic-record omissions, never complete normalization.
CREATE FUNCTION edda_catalog.prepared_manifest_usable(m JSONB) RETURNS BOOLEAN
LANGUAGE plpgsql IMMUTABLE SET search_path=pg_catalog,pg_temp AS $$
DECLARE q JSONB;
BEGIN
 IF m IS NULL OR jsonb_typeof(m)<>'object' OR octet_length(m::text)>1048576 OR m->'coverage'->>'status' IS DISTINCT FROM 'partial' THEN RETURN false;END IF;
 IF m->>'format_version' IN ('1','2') AND (m->'format_version')::text IN ('1','2') THEN RETURN m->'source_scan_complete' IS NOT DISTINCT FROM 'true'::jsonb;END IF;
 IF (m->'format_version')::text IS DISTINCT FROM '3' OR m->>'source' IS DISTINCT FROM 'spansh'
 OR m->'source_scan_complete' IS DISTINCT FROM 'false'::jsonb OR m->'source_eof_verified' IS DISTINCT FROM 'true'::jsonb OR m->'normalization_complete' IS DISTINCT FROM 'false'::jsonb THEN RETURN false;END IF;
 q:=m->'quarantine';
 IF jsonb_typeof(q) IS DISTINCT FROM 'object' OR EXISTS(SELECT 1 FROM jsonb_object_keys(q) k WHERE k<>ALL(ARRAY['version','bytes','sha256'])) THEN RETURN false;END IF;
 RETURN coalesce((m->'normalizer_revision')::text ~ '^[0-9]{1,5}$' AND (m->>'normalizer_revision')::integer BETWEEN 4 AND 65535
 AND (m->'quarantined_records')::text ~ '^[0-9]{1,4}$' AND (m->>'quarantined_records')::integer BETWEEN 1 AND 1024
 AND (m->'systems_scanned')::text ~ '^[0-9]{1,20}$' AND (m->'systems_accepted')::text ~ '^[0-9]{1,20}$' AND (m->'systems_selected')::text ~ '^[0-9]{1,20}$'
 AND (m->>'systems_scanned')::numeric BETWEEN 1 AND 18446744073709551615 AND (m->>'systems_accepted')::numeric BETWEEN 0 AND 18446744073709551615
 AND (m->>'systems_accepted')::numeric+(m->>'quarantined_records')::integer=(m->>'systems_scanned')::numeric
 AND (m->>'systems_selected')::numeric BETWEEN 0 AND (m->>'systems_accepted')::numeric
 AND (q->'version')::text='1' AND (q->'bytes')::text ~ '^[0-9]{1,7}$' AND (q->>'bytes')::integer BETWEEN 1 AND 1048576
 AND jsonb_typeof(q->'sha256')='string' AND q->>'sha256' ~ '^[a-f0-9]{64}$',false);
END $$;

CREATE OR REPLACE FUNCTION edda_catalog.public_source_manifest(m JSONB) RETURNS JSONB
LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $function$
WITH safe AS (
 SELECT coalesce(jsonb_object_agg(key,value),'{}'::jsonb) AS value
 FROM jsonb_each(CASE WHEN jsonb_typeof(m)='object' THEN m ELSE '{}'::jsonb END)
 WHERE (key IN ('source_sha256','output_sha256','public_system_sha256') AND jsonb_typeof(value)='string' AND value#>>'{}' ~ '^[a-fA-F0-9]{64}$')
 OR (key='source' AND value IN ('"edsm"'::jsonb,'"spansh"'::jsonb))
 OR (key IN ('format_version','normalizer_revision','source_bytes','output_bytes','systems_scanned','systems_selected','systems_located','systems_unlocated','bodies_selected') AND jsonb_typeof(value)='number' AND value::text ~ '^[0-9]{1,20}$')
 OR (key IN ('source_scan_complete','gzip_integrity_checked') AND jsonb_typeof(value)='boolean')
 OR (m->>'format_version'='3' AND key IN ('quarantined_records','systems_accepted') AND jsonb_typeof(value)='number' AND value::text ~ '^[0-9]{1,20}$')
 OR (m->>'format_version'='3' AND key IN ('source_eof_verified','normalization_complete') AND jsonb_typeof(value)='boolean')
 OR (key='projection_families' AND CASE WHEN jsonb_typeof(value)='array' THEN jsonb_array_length(value) BETWEEN 1 AND 2 AND value <@ '["system","body"]'::jsonb ELSE false END)
), acquisition AS (
 SELECT coalesce(jsonb_object_agg(key,value),'{}'::jsonb) AS value
 FROM jsonb_each(CASE WHEN jsonb_typeof(m->'regional_acquisition')='object' THEN m->'regional_acquisition' ELSE '{}'::jsonb END)
 WHERE (key='method' AND value='"edsm_public_api"'::jsonb)
 OR (key='selected_systems' AND jsonb_typeof(value)='number' AND value::text ~ '^[0-9]{1,20}$')
 OR (key='selection_truncated' AND jsonb_typeof(value)='boolean')
 OR (key='retrieved_at' AND jsonb_typeof(value)='string' AND length(value#>>'{}')<=64 AND value#>>'{}' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]{1,9})?(Z|[+-][0-9]{2}:[0-9]{2})$')
)
SELECT safe.value || jsonb_build_object('public_manifest_version',CASE WHEN m->>'format_version'='3' THEN 2 ELSE 1 END,'coverage',jsonb_build_object('status','partial','reason',CASE WHEN m->>'format_version'='3' THEN 'source_records_quarantined; supplied EOF is not normalization completeness' ELSE 'retained public source fields only; no geographic completeness claim' END))
 || CASE WHEN acquisition.value='{}'::jsonb THEN '{}'::jsonb ELSE jsonb_build_object('regional_acquisition',acquisition.value) END
FROM safe,acquisition
$function$;

CREATE OR REPLACE FUNCTION edda_ingestion.validate_runtime_source() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
BEGIN
 IF edda_ingestion.import_operator() THEN RETURN NEW;END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF TG_TABLE_NAME='source_reference' THEN
  IF TG_OP<>'INSERT' THEN RAISE EXCEPTION 'verified source reference is immutable';END IF;
  IF NEW.id!~'^[a-fA-F0-9]{64}$' OR NEW.manifest_sha256!~'^[a-fA-F0-9]{64}$' OR NEW.output_sha256!~'^[a-fA-F0-9]{64}$' OR NEW.upstream_sha256!~'^[a-fA-F0-9]{64}$'
  OR jsonb_typeof(NEW.manifest)<>'object' OR octet_length(NEW.manifest::text)>1048576
  OR NOT(NEW.manifest ?& ARRAY['source','source_sha256','output_sha256','format_version','source_scan_complete','coverage','systems_selected','bodies_selected'])
  OR jsonb_typeof(NEW.manifest->'source') IS DISTINCT FROM 'string' OR jsonb_typeof(NEW.manifest->'source_sha256') IS DISTINCT FROM 'string' OR jsonb_typeof(NEW.manifest->'output_sha256') IS DISTINCT FROM 'string'
  OR NOT edda_catalog.prepared_manifest_usable(NEW.manifest)
  OR jsonb_typeof(NEW.manifest->'systems_selected') IS DISTINCT FROM 'number' OR (NEW.manifest->'systems_selected')::text!~'^[0-9]{1,3}$'
  OR jsonb_typeof(NEW.manifest->'bodies_selected') IS DISTINCT FROM 'number' OR (NEW.manifest->'bodies_selected')::text!~'^[0-9]{1,6}$'
  OR (NEW.manifest ? 'normalizer_revision' AND (jsonb_typeof(NEW.manifest->'normalizer_revision')<>'number' OR (NEW.manifest->'normalizer_revision')::text!~'^[0-9]{1,5}$'))
  OR coalesce(array_ndims(NEW.systems),1)<>1
  OR abs(extract(epoch FROM (NEW.created_at-clock_timestamp())))>1
  OR NEW.manifest->>'source' IS DISTINCT FROM NEW.provider OR NEW.manifest->>'output_sha256' IS DISTINCT FROM NEW.output_sha256 OR NEW.manifest->>'source_sha256' IS DISTINCT FROM NEW.upstream_sha256
  OR coalesce((NEW.manifest->>'normalizer_revision')::integer,(NEW.manifest->>'format_version')::integer) IS DISTINCT FROM NEW.normalizer_revision
  OR (NEW.manifest->>'systems_selected')::bigint IS DISTINCT FROM cardinality(NEW.systems) OR (NEW.manifest->>'bodies_selected')::bigint IS DISTINCT FROM NEW.bodies
  OR NEW.manifest->'coverage'->>'status' IS DISTINCT FROM 'partial'
  OR NEW.id IS DISTINCT FROM encode(sha256(convert_to(NEW.manifest_sha256||':'||(NEW.manifest->'output_sha256')::text,'UTF8')),'hex')
  OR EXISTS(SELECT 1 FROM unnest(NEW.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
  OR (SELECT count(DISTINCT a) FROM unnest(NEW.systems) a)<>cardinality(NEW.systems)
  THEN RAISE EXCEPTION 'invalid bounded immutable source reference';END IF;
  -- ON CONFLICT retry remains inert at capacity; only a new identity reserves.
  IF NOT EXISTS(SELECT 1 FROM edda_ingestion.source_reference WHERE id=NEW.id) AND ((SELECT count(*) FROM edda_ingestion.source_reference)>=4096 OR (SELECT coalesce(sum(bytes),0) FROM edda_ingestion.source_reference)+NEW.bytes>4294967296) THEN RAISE EXCEPTION 'source registry row/byte capacity reached';END IF;
 ELSIF TG_TABLE_NAME='source_scope' THEN
  IF TG_OP<>'INSERT' THEN RAISE EXCEPTION 'verified source scope is immutable';END IF;
  IF NOT EXISTS(SELECT 1 FROM edda_ingestion.source_reference s WHERE s.id=NEW.source_id AND NEW.system_address=ANY(s.systems)
   AND NEW.unknown_times<=greatest(1,s.bodies) AND (s.manifest->>'format_version'<>'3' OR NEW.unknown_times>=1) AND coalesce(s.manifest->'projection_families','["system","body"]'::jsonb) ? CASE WHEN NEW.tier='system_coordinates' THEN 'system' ELSE 'body' END)
  THEN RAISE EXCEPTION 'source capability is outside verified bounded scope';END IF;
 ELSE
  IF TG_OP='UPDATE' AND NEW.source_id IS DISTINCT FROM OLD.source_id THEN RAISE EXCEPTION 'source access identity is immutable';END IF;
  IF NEW.directory IS NOT NULL AND (NEW.directory!~'^/' OR octet_length(NEW.directory)>4096 OR NEW.directory~'[[:cntrl:]]') THEN RAISE EXCEPTION 'invalid bounded local source path';END IF;
  IF TG_OP='UPDATE' AND (NEW.directory,NEW.state) IS DISTINCT FROM (OLD.directory,OLD.state)
   AND EXISTS(SELECT 1 FROM edda_ingestion.work WHERE source_id=OLD.source_id AND state='leased' AND lease_until>clock_timestamp())
  THEN RAISE EXCEPTION 'source is protected by an active lease';END IF;
 END IF;RETURN NEW;
END $$;

CREATE OR REPLACE FUNCTION edda_ingestion.choose_source(p_job TEXT) RETURNS TEXT LANGUAGE sql VOLATILE SECURITY DEFINER
SET search_path=pg_catalog,pg_temp AS $$
 SELECT s.id FROM edda_ingestion.source_reference s JOIN edda_ingestion.source_access a ON a.source_id=s.id CROSS JOIN edda_ingestion.work w
 WHERE w.id=p_job AND a.state='available' AND w.systems <@ s.systems AND s.bytes<=w.max_bytes AND s.bodies<=w.max_bodies AND s.normalizer_revision>=w.required_revision
 AND (w.required_observed_after IS NULL OR s.manifest->>'format_version'<>'3')
 AND NOT EXISTS(SELECT 1 FROM unnest(w.systems) address WHERE NOT EXISTS(SELECT 1 FROM edda_ingestion.source_scope c WHERE c.source_id=s.id AND c.system_address=address AND c.tier=w.tier AND (w.required_observed_after IS NULL OR (c.unknown_times=0 AND c.earliest_observed_at>=w.required_observed_after))))
 ORDER BY s.normalizer_revision DESC,s.created_at DESC,s.id LIMIT 1
$$;

CREATE OR REPLACE FUNCTION edda_ingestion.catalog_import_claim(p_job TEXT,p_fence BIGINT,p_worker TEXT,p_source TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE w edda_ingestion.work%ROWTYPE;s edda_ingestion.source_reference%ROWTYPE;
BEGIN
 IF p_job IS NULL OR length(p_job)>64 OR p_fence IS NULL OR p_fence<1 OR p_worker IS NULL OR p_worker!~'^[A-Za-z0-9_.-]{1,128}$' OR p_source IS NULL OR p_source!~'^[a-fA-F0-9]{64}$' THEN RAISE EXCEPTION 'invalid bounded import lease';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO STRICT w FROM edda_ingestion.work WHERE id=p_job FOR UPDATE;
 IF w.state<>'leased' OR w.fence<>p_fence OR w.worker_id IS DISTINCT FROM p_worker OR w.source_id IS DISTINCT FROM p_source OR w.lease_until<=clock_timestamp() OR w.retry_deadline<=clock_timestamp() THEN RAISE EXCEPTION 'import lease is stale or expired';END IF;
 SELECT * INTO STRICT s FROM edda_ingestion.source_reference WHERE id=p_source;
 IF cardinality(w.systems) NOT BETWEEN 1 AND 64 OR cardinality(s.systems) NOT BETWEEN 1 AND 64 OR EXISTS(SELECT 1 FROM unnest(w.systems||s.systems) a WHERE a IS NULL OR a NOT BETWEEN 0 AND 18446744073709551615)
 OR s.bytes NOT BETWEEN 1 AND 67108864 OR s.bodies NOT BETWEEN 0 AND 100000 OR s.bytes>w.max_bytes OR s.bodies>w.max_bodies OR w.max_bytes NOT BETWEEN 1 AND 67108864 OR w.max_bodies NOT BETWEEN 1 AND 100000 OR NOT(w.systems<@s.systems) OR s.normalizer_revision<w.required_revision
 OR NOT edda_catalog.prepared_manifest_usable(s.manifest)
 OR (w.required_observed_after IS NOT NULL AND s.manifest->>'format_version'='3')
 OR NOT EXISTS(SELECT 1 FROM edda_ingestion.source_access WHERE source_id=p_source AND state='available')
 OR EXISTS(SELECT 1 FROM unnest(w.systems) a WHERE NOT EXISTS(SELECT 1 FROM edda_ingestion.source_scope c WHERE c.source_id=s.id AND c.system_address=a AND c.tier=w.tier AND (w.required_observed_after IS NULL OR (c.unknown_times=0 AND c.earliest_observed_at>=w.required_observed_after))))
 OR NOT EXISTS(SELECT 1 FROM edda_ingestion.attempt WHERE job_id=w.id AND fence=w.fence AND source_id=s.id AND worker_id=p_worker AND state='running')
 THEN RAISE EXCEPTION 'source does not satisfy frozen import scope and budgets';END IF;
 RETURN jsonb_build_object('job_id',w.id,'fence',w.fence,'worker_id',p_worker,'source_id',s.id,
 'systems',to_jsonb(w.systems::text[]),'tier',w.tier,'max_bytes',w.max_bytes,'max_bodies',w.max_bodies,
 'required_generation',w.required_generation,'required_revision',w.required_revision,'required_observed_after',w.required_observed_after::text,
 'lease_until',w.lease_until::text,'retry_deadline',w.retry_deadline::text,
 'source_systems',to_jsonb(s.systems::text[]),'source_bytes',s.bytes,'source_bodies',s.bodies,
 'provider',s.provider,'manifest_sha256',s.manifest_sha256,'output_sha256',s.output_sha256,'upstream_sha256',s.upstream_sha256,'normalizer_revision',s.normalizer_revision);
END $$;

CREATE OR REPLACE FUNCTION edda_catalog.begin_leased_import(p_job TEXT,p_fence BIGINT,p_worker TEXT,p_source TEXT,p_manifest TEXT) RETURNS UUID
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE v_claim JSONB;v_manifest JSONB;v_families JSONB;v_snapshot TEXT;v_key TEXT;v_prior TEXT;v_revision INTEGER;v_token UUID;
BEGIN
 IF p_manifest IS NULL OR octet_length(p_manifest)>1048576 THEN RAISE EXCEPTION 'invalid bounded public manifest';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF EXISTS(SELECT 1 FROM edda_retention.import_session WHERE transaction_id=txid_current()) THEN RAISE EXCEPTION 'one import session per transaction';END IF;
 v_claim:=edda_ingestion.catalog_import_claim(p_job,p_fence,p_worker,p_source);
 IF encode(sha256(convert_to(p_manifest,'UTF8')),'hex') IS DISTINCT FROM v_claim->>'manifest_sha256' THEN RAISE EXCEPTION 'registered source manifest changed';END IF;
 v_manifest:=p_manifest::jsonb;
 IF NOT edda_catalog.prepared_manifest_usable(v_manifest)
 OR v_manifest->>'source' IS DISTINCT FROM v_claim->>'provider' OR v_manifest->>'source_sha256' IS DISTINCT FROM v_claim->>'upstream_sha256'
 OR v_manifest->>'output_sha256' IS DISTINCT FROM v_claim->>'output_sha256'
 OR (v_manifest->>'systems_selected')::bigint IS DISTINCT FROM jsonb_array_length(v_claim->'source_systems') OR (v_manifest->>'bodies_selected')::bigint IS DISTINCT FROM (v_claim->>'source_bodies')::bigint THEN RAISE EXCEPTION 'source manifest differs from verified registry';END IF;
 v_revision:=coalesce((v_manifest->>'normalizer_revision')::integer,(v_manifest->>'format_version')::integer);
 IF v_revision IS DISTINCT FROM (v_claim->>'normalizer_revision')::integer THEN RAISE EXCEPTION 'registered normalizer revision changed';END IF;
 v_families:=coalesce(v_manifest->'projection_families','["system","body"]'::jsonb);
 IF jsonb_typeof(v_families)<>'array' OR jsonb_array_length(v_families) NOT BETWEEN 1 AND 2 OR NOT(v_families<@'["system","body"]'::jsonb) THEN RAISE EXCEPTION 'invalid public projection families';END IF;
 SELECT jsonb_agg(v ORDER BY v) INTO v_families FROM (SELECT DISTINCT v FROM jsonb_array_elements(v_families) v) f;
 IF v_manifest ? 'public_system_sha256' AND v_manifest->'public_system_sha256'<>'null'::jsonb AND (jsonb_typeof(v_manifest->'public_system_sha256')<>'string' OR v_manifest->>'public_system_sha256'!~'^[a-fA-F0-9]{64}$') THEN RAISE EXCEPTION 'invalid companion public coordinate digest';END IF;
 v_snapshot:=lower(v_claim->>'upstream_sha256')||':'||lower(coalesce(v_manifest->>'public_system_sha256',''));
 SELECT artifact_key INTO v_prior FROM edda_catalog.source_artifact WHERE provider=v_claim->>'provider' AND source_sha256=v_claim->>'upstream_sha256' AND output_sha256=v_claim->>'output_sha256' AND normalizer_revision=v_revision AND source_snapshot_key=v_snapshot AND (SELECT jsonb_agg(v ORDER BY v) FROM (SELECT DISTINCT v FROM jsonb_array_elements(coalesce(manifest->'projection_families','["system","body"]'::jsonb)) v) family_set)=v_families ORDER BY artifact_key LIMIT 1;
 v_key:=coalesce(v_prior,encode(sha256(convert_to((v_claim->>'provider')||':'||v_snapshot||':'||(v_claim->>'output_sha256')||':'||v_revision::text||':'||replace(v_families::text,', ',','),'UTF8')),'hex'));
 IF v_prior IS NULL THEN
  INSERT INTO edda_catalog.source_artifact(artifact_key,provider,source_sha256,output_sha256,manifest,coverage_status,normalizer_revision,source_snapshot_key) VALUES(v_key,v_claim->>'provider',v_claim->>'upstream_sha256',v_claim->>'output_sha256',edda_catalog.public_source_manifest(v_manifest),'partial',v_revision,v_snapshot);
 END IF;
 v_token:=gen_random_uuid();
 INSERT INTO edda_retention.import_session(token,transaction_id,operator_login,claim,artifact_key,provider,families,tier,next_generation,already_loaded)
 SELECT v_token,txid_current(),session_user,v_claim,v_key,v_claim->>'provider',v_families,v_claim->>'tier',generation+1,v_prior IS NOT NULL FROM edda_catalog.catalog_state WHERE singleton;
 RETURN v_token;
END $$;

CREATE OR REPLACE FUNCTION edda_catalog.finish_leased_import(p_token UUID,p_output_sha256 TEXT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE c edda_retention.import_session%ROWTYPE;v_all NUMERIC[];v_scope NUMERIC[];v_current JSONB;v_receipt JSONB;v_unknown_systems BIGINT;v_unknown_bodies BIGINT;v_actual TEXT;
BEGIN
 SELECT * INTO STRICT c FROM edda_retention.import_session WHERE token=p_token AND transaction_id=txid_current() AND operator_login=session_user FOR UPDATE;
 IF c.state<>'open' THEN RAISE EXCEPTION 'import already finalized';END IF;
 v_current:=edda_ingestion.catalog_import_claim(c.claim->>'job_id',(c.claim->>'fence')::bigint,c.claim->>'worker_id',c.claim->>'source_id');
 IF v_current IS DISTINCT FROM c.claim THEN RAISE EXCEPTION 'frozen import lease changed';END IF;
 SELECT array_agg(x::numeric ORDER BY x::numeric) INTO v_all FROM jsonb_array_elements_text(c.claim->'source_systems') x;
 SELECT array_agg(x::numeric ORDER BY x::numeric) INTO v_scope FROM jsonb_array_elements_text(c.claim->'systems') x;
 IF p_output_sha256 IS DISTINCT FROM c.claim->>'output_sha256' OR c.scanned_bytes<>(c.claim->>'source_bytes')::bigint OR c.systems<>cardinality(v_all) OR c.bodies<>(c.claim->>'source_bodies')::bigint
 OR NOT(c.source_seen @> v_all AND c.source_seen <@ v_all AND c.selected_seen @> v_scope AND c.selected_seen <@ v_scope)
 THEN RAISE EXCEPTION 'incomplete or changed prepared stream';END IF;
 -- Aggregate only the already bounded raw byte spool, never arbitrary JSON.
 -- The cap bounds this final checksum buffer to 64MiB independently of callers.
 IF (SELECT coalesce(sum(octet_length(raw)),0) FROM edda_retention.import_chunk WHERE token=p_token)<>c.scanned_bytes OR c.scanned_bytes>67108864 THEN RAISE EXCEPTION 'prepared checksum spool changed';END IF;
 SELECT encode(sha256(string_agg(raw,''::bytea ORDER BY record_ordinal,chunk_ordinal)),'hex') INTO v_actual FROM edda_retention.import_chunk WHERE token=p_token;
 IF v_actual IS DISTINCT FROM c.claim->>'output_sha256' THEN RAISE EXCEPTION 'prepared stream digest mismatch';END IF;
 IF c.merged_systems>0 OR NOT c.already_loaded THEN UPDATE edda_catalog.catalog_state SET generation=c.next_generation WHERE singleton;END IF;
 SELECT count(*) FILTER(WHERE entity_kind='system' AND resolved_system_id IS NULL),count(*) FILTER(WHERE entity_kind='body' AND resolved_body_id IS NULL) INTO v_unknown_systems,v_unknown_bodies FROM edda_catalog.unresolved_public_entity WHERE artifact_key=c.artifact_key;
 v_receipt:=jsonb_build_object('artifact_key',c.artifact_key,'already_loaded',c.already_loaded,'rehydrated_systems',c.rehydrated_systems,'audited_systems',c.audited_systems,
 'systems',c.systems,'bodies',c.bodies,'scanned_bytes',c.scanned_bytes,'discarded_systems',c.discarded_systems,'merged_systems',c.merged_systems,'coverage','partial','unresolved_systems',v_unknown_systems,'unresolved_bodies',v_unknown_bodies);
 IF EXISTS(SELECT 1 FROM edda_catalog.source_artifact WHERE artifact_key=c.artifact_key AND manifest->>'format_version'='3') THEN
  v_receipt:=v_receipt||(SELECT jsonb_build_object('quarantined_records',manifest->'quarantined_records','source_eof_verified',true,'normalization_complete',false) FROM edda_catalog.source_artifact WHERE artifact_key=c.artifact_key);
 END IF;
 UPDATE edda_retention.import_session SET state='finished',receipt=v_receipt WHERE token=p_token;RETURN v_receipt;
END $$;

-- This guard covers both operator Rust imports and the restricted SQL merge port.
CREATE FUNCTION edda_retention.enforce_source_quarantine_coverage() RETURNS TRIGGER
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
BEGIN
 IF EXISTS(SELECT 1 FROM edda_catalog.source_artifact WHERE artifact_key=NEW.artifact_key AND manifest->>'format_version'='3') THEN
  IF NEW.status='complete' THEN NEW.status:='partial';END IF;
  IF NOT(NEW.reasons ? 'source_records_quarantined') THEN NEW.reasons:=NEW.reasons||'["source_records_quarantined"]'::jsonb;END IF;
  NEW.unknown_observation_times:=greatest(1,NEW.unknown_observation_times);
 END IF;RETURN NEW;
END $$;
CREATE TRIGGER source_quarantine_coverage BEFORE INSERT OR UPDATE ON edda_catalog.source_system_coverage
FOR EACH ROW EXECUTE FUNCTION edda_retention.enforce_source_quarantine_coverage();
REVOKE ALL ON FUNCTION edda_catalog.prepared_manifest_usable(JSONB),edda_retention.enforce_source_quarantine_coverage() FROM PUBLIC;

-- Assign only new34 objects when upgrading an immutable bound profile.
-- Existing function replacements retain their OIDs/owners/ACLs unchanged.
DO $$
DECLARE binding JSONB;binding_version INTEGER;schema_name TEXT;owner_name TEXT;owner_id OID;
BEGIN
 IF pg_catalog.to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
  SELECT version,roles INTO binding_version,binding FROM edda_runtime.role_binding WHERE singleton;
  IF FOUND THEN
   IF binding_version<>1 OR (SELECT count(DISTINCT name) FROM unnest(ARRAY[binding->>'catalog_owner',binding->>'ingestion_owner',binding->>'cache_owner',binding->>'cache_runtime',binding->>'importer_runtime',binding->>'public_reader']) name)<>6 THEN RAISE EXCEPTION 'unsafe bound source quarantine profile';END IF;
   FOREACH schema_name IN ARRAY ARRAY['edda_catalog','edda_ingestion','edda_retention'] LOOP
    owner_name:=binding->>CASE schema_name WHEN 'edda_ingestion' THEN 'ingestion_owner' ELSE 'catalog_owner' END;
    IF owner_name IS NULL OR owner_name!~'^edda_[a-z0-9_]*$' OR length(owner_name)>63 THEN RAISE EXCEPTION 'unsafe bound quarantine owner';END IF;
    SELECT oid INTO owner_id FROM pg_catalog.pg_roles WHERE rolname=owner_name AND NOT(rolcanlogin OR rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls);
    IF owner_id IS NULL OR EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE roleid=owner_id OR member=owner_id) OR NOT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname=schema_name AND nspowner=owner_id) THEN RAISE EXCEPTION 'bound quarantine owner must remain isolated and own its schema';END IF;
   END LOOP;
   EXECUTE format('ALTER FUNCTION edda_catalog.prepared_manifest_usable(jsonb) OWNER TO %I',binding->>'catalog_owner');
   EXECUTE format('ALTER FUNCTION edda_retention.enforce_source_quarantine_coverage() OWNER TO %I',binding->>'catalog_owner');
   EXECUTE format('GRANT EXECUTE ON FUNCTION edda_catalog.prepared_manifest_usable(jsonb) TO %I',binding->>'ingestion_owner');
  END IF;
 END IF;
END $$;

