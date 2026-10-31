-- Owners: ingestion resource evidence; catalog cost/guarded plan; cache policy.
-- Explicit dry-run only. No scheduler, physical reclamation claim or policy default.
CREATE FUNCTION edda_ingestion.watermark_resource_snapshot() RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE r JSONB;o edda_ingestion.resource_observation%ROWTYPE;revision BIGINT;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT p.revision INTO revision FROM edda_ingestion.resource_policy p WHERE singleton;
 IF NOT FOUND THEN RETURN jsonb_build_object('allowed',false,'reason','resource_policy_unconfigured','measurement_scope','unknown_or_stale');END IF;
 SELECT * INTO o FROM edda_ingestion.resource_observation WHERE singleton;
 -- Offline restore deliberately invalidates observations and closes CONNECT.
 -- Refuse that unknown evidence without needing the live-size CONNECT right.
 IF o.singleton IS NULL OR NOT o.valid OR o.policy_revision<>revision THEN
  RETURN jsonb_build_object('allowed',false,'reason','resource_observation_unknown','measurement_scope','unknown_or_stale','policy_revision',revision,'observed_at',o.observed_at::text,'pg_started_at',o.pg_started_at::text);
 END IF;
 r:=edda_ingestion.resource_admission(0,0,0);
 RETURN r||jsonb_build_object('observed_at',o.observed_at::text,'pg_started_at',o.pg_started_at::text);
END $$;

-- One metadata row per catalog plan; existing 1024-plan capacity and explicit
-- catalog history cleanup bound this table too. No runtime direct table access.
CREATE TABLE edda_cache.watermark_plan (
 plan_id TEXT PRIMARY KEY REFERENCES edda_retention.eviction_plan(id) ON DELETE CASCADE,
 frozen JSONB NOT NULL CHECK(jsonb_typeof(frozen)='object' AND octet_length(frozen::text)<=65536)
);

CREATE FUNCTION edda_retention.select_watermark_plan(
 p_tier TEXT,p_after BIGINT,p_scan INTEGER,p_systems INTEGER,p_rows INTEGER,p_probe INTEGER,
 p_bytes BIGINT,p_target BIGINT,p_age INTEGER,p_center FLOAT8[],p_generation BIGINT,p_guard BIGINT,p_policy TEXT)
RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE g edda_retention.guard_snapshot%ROWTYPE;ids BIGINT[];sid BIGINT;point FLOAT8[];distance FLOAT8;
 m RECORD;c RECORD;cost_cursor REFCURSOR;rows BIGINT;bytes BIGINT;probed BIGINT:=0;probe_bytes BIGINT:=0;latest TIMESTAMPTZ;
 unknown_time BOOLEAN;body_seen BOOLEAN;overflowed BOOLEAN;exhausted BOOLEAN:=false;
 selected BIGINT[]:='{}';selected_rows BIGINT:=0;selected_bytes BIGINT:=0;selected_candidates JSONB:='[]';
 candidates JSONB:='[]';protected INTEGER:=0;unknown_position INTEGER:=0;unknown_age INTEGER:=0;over_budget INTEGER:=0;
 examined INTEGER:=0;last_id BIGINT:=p_after;more BOOLEAN;plan JSONB;
BEGIN
 IF p_tier IS NULL OR p_tier NOT IN ('body_details','body_materials') OR p_after IS NULL OR p_after<0
 OR p_scan IS NULL OR p_scan NOT BETWEEN 1 AND 1000 OR p_systems IS NULL OR p_systems NOT BETWEEN 1 AND 100
 OR p_rows IS NULL OR p_rows NOT BETWEEN 1 AND 250000 OR p_probe IS NULL OR p_probe NOT BETWEEN p_rows AND 1000000
 OR p_bytes IS NULL OR p_bytes NOT BETWEEN 1 AND 4294967296 OR p_target IS NULL OR p_target NOT BETWEEN 1 AND 1099511627776
 OR p_age IS NULL OR p_age NOT BETWEEN 0 AND 315360000 OR p_center IS NULL OR cardinality(p_center)<>3 OR array_ndims(p_center)<>1 OR array_lower(p_center,1)<>1
 OR EXISTS(SELECT 1 FROM unnest(p_center) n WHERE n IS NULL OR NOT(n BETWEEN '-1.7976931348623157e308'::float8 AND '1.7976931348623157e308'::float8))
 OR p_generation IS NULL OR p_generation<0 OR p_guard IS NULL OR p_guard<0 OR p_policy IS NULL OR p_policy!~'^[A-Za-z0-9_.-]{1,128}$'
 THEN RAISE EXCEPTION 'invalid bounded watermark selection';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO STRICT g FROM edda_retention.guard_snapshot WHERE singleton FOR UPDATE;
 IF (SELECT generation FROM edda_catalog.catalog_state WHERE singleton)<>p_generation OR NOT g.complete
 OR g.catalog_generation IS DISTINCT FROM p_generation OR g.revision<>p_guard OR g.policy_version IS DISTINCT FROM p_policy
 OR g.valid_until IS NULL OR g.valid_until<=clock_timestamp() THEN RAISE EXCEPTION 'current complete protection required for watermark selection';END IF;
 SELECT coalesce(array_agg(id ORDER BY id),'{}'::bigint[]) INTO ids FROM
 (SELECT id FROM edda_catalog.system_catalog WHERE id>p_after ORDER BY id LIMIT p_scan+1) page;
 more:=cardinality(ids)>p_scan;
 FOREACH sid IN ARRAY ids[1:p_scan] LOOP
  IF probed>=p_probe OR probe_bytes>=p_bytes THEN exhausted:=true;EXIT;END IF;
  examined:=examined+1;last_id:=sid;
  IF EXISTS(SELECT 1 FROM edda_retention.system_guard WHERE system_id=sid) THEN protected:=protected+1;CONTINUE;END IF;
  SELECT ARRAY[x_ly,y_ly,z_ly] INTO point FROM edda_catalog.system_positions WHERE system_id=sid;
  IF point IS NULL THEN unknown_position:=unknown_position+1;CONTINUE;END IF;
  distance:=public.cube(point) OPERATOR(public.<->) public.cube(p_center);
  IF NOT(distance BETWEEN 0 AND '1.7976931348623157e308'::float8) THEN unknown_position:=unknown_position+1;CONTINUE;END IF;
  rows:=0;bytes:=0;latest:=NULL;unknown_time:=false;body_seen:=false;overflowed:=false;
  -- Work rows match existing catalog work_rows. Each query has a global probe
  -- limit+1; the cursor also stops at the first tuple beyond the byte budget.
  -- Explicit FETCH-one avoids PL/pgSQL FOR's multi-row prefetch after a byte
  -- limit is reached. The final over-limit tuple is counted and never selected.
  OPEN cost_cursor FOR SELECT * FROM (
   SELECT pg_column_size(o)::bigint AS bytes,o.observed_at AS source_time,true AS body
    FROM edda_catalog.body_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id
    WHERE b.system_id=sid AND (p_tier='body_details' OR o.materials_retained)
   UNION ALL SELECT pg_column_size(o)::bigint,NULL::timestamptz,false FROM edda_catalog.body_material_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id WHERE b.system_id=sid
   UNION ALL SELECT pg_column_size(o)::bigint,NULL::timestamptz,false FROM edda_catalog.unresolved_material_observation o JOIN edda_catalog.body_catalog b ON b.id=o.body_id WHERE b.system_id=sid
   UNION ALL SELECT pg_column_size(o)::bigint,NULL::timestamptz,false FROM edda_catalog.body_parent_observation o WHERE o.system_id=sid AND p_tier='body_details'
   UNION ALL SELECT pg_column_size(o)::bigint,NULL::timestamptz,false FROM edda_catalog.source_system_coverage o WHERE o.system_id=sid AND o.status IN ('partial','complete') AND (o.tier='body_materials' OR (p_tier='body_details' AND o.tier='body_details'))
  ) cost LIMIT least(p_rows+1,p_probe-probed+1);
  LOOP
   FETCH cost_cursor INTO m;EXIT WHEN NOT FOUND;
   probed:=probed+1;probe_bytes:=probe_bytes+m.bytes;rows:=rows+1;bytes:=bytes+m.bytes;
   IF probed>p_probe OR probe_bytes>p_bytes THEN exhausted:=true;overflowed:=true;EXIT;END IF;
   IF rows>p_rows THEN overflowed:=true;EXIT;END IF;
   IF m.body THEN
    body_seen:=true;
    IF m.source_time IS NULL OR NOT isfinite(m.source_time) THEN unknown_time:=true;
    ELSE latest:=greatest(latest,m.source_time);END IF;
   END IF;
  END LOOP;
  CLOSE cost_cursor;
  IF overflowed THEN over_budget:=over_budget+1;CONTINUE;END IF;
  IF rows=0 THEN CONTINUE;END IF;
  IF NOT body_seen OR unknown_time OR latest IS NULL OR latest>clock_timestamp() OR latest>clock_timestamp()-p_age*interval '1 second'
  THEN unknown_age:=unknown_age+1;CONTINUE;END IF;
  candidates:=candidates||jsonb_build_array(jsonb_build_object('system_id',sid,'rows',rows,'logical_tuple_bytes',bytes,'latest_source_time',latest::text,'distance_ly',distance));
 END LOOP;
 FOR c IN SELECT value AS candidate FROM jsonb_array_elements(candidates)
  ORDER BY (value->>'latest_source_time')::timestamptz,(value->>'distance_ly')::float8 DESC,(value->>'system_id')::bigint LOOP
  IF cardinality(selected)>=p_systems OR selected_bytes>=p_target THEN EXIT;END IF;
  IF selected_rows+(c.candidate->>'rows')::bigint>p_rows OR selected_bytes+(c.candidate->>'logical_tuple_bytes')::bigint>p_bytes THEN over_budget:=over_budget+1;CONTINUE;END IF;
  selected:=array_append(selected,(c.candidate->>'system_id')::bigint);
  selected_rows:=selected_rows+(c.candidate->>'rows')::bigint;selected_bytes:=selected_bytes+(c.candidate->>'logical_tuple_bytes')::bigint;
  selected_candidates:=selected_candidates||jsonb_build_array(c.candidate);
 END LOOP;
 IF cardinality(selected)>0 THEN plan:=edda_retention.plan_eviction(selected,p_tier,p_rows,60);END IF;
 RETURN jsonb_build_object('status',CASE WHEN plan IS NULL THEN 'no_eligible_within_budget' ELSE 'planned' END,
 'ranking_version','source-age-distance-v1','selection_scope','bounded_system_id_page_not_global_oldest','plan',plan,'candidates',selected_candidates,
 'examined_systems',examined,'next_after_system_id',last_id,'more_systems',more OR last_id<coalesce(ids[least(p_scan,cardinality(ids))],last_id),
 'probed_rows',probed,'probed_logical_tuple_bytes',probe_bytes,'probe_exhausted',exhausted,
 'selected_rows',selected_rows,'selected_logical_tuple_bytes',selected_bytes,'logical_target_reached',selected_bytes>=p_target,
 'skipped_protected',protected,'skipped_unknown_coordinates',unknown_position,'skipped_unknown_or_recent_source_time',unknown_age,'skipped_cost_budget',over_budget,
 'max_selected_rows',p_rows,'max_probe_rows',p_probe,'max_logical_tuple_bytes',p_bytes);
END $$;

CREATE FUNCTION edda_cache.select_watermark_plan(p_tier TEXT,p_after BIGINT,p_scan INTEGER,p_systems INTEGER,p_rows INTEGER,p_probe INTEGER,p_bytes BIGINT,p_age INTEGER)
RETURNS JSONB LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE policy JSONB;policy_revision BIGINT;i edda_cache.interest%ROWTYPE;when_seen TIMESTAMPTZ;r JSONB;after_resource JSONB;
 protection JSONB;generation BIGINT;guard BIGINT;center FLOAT8[];result JSONB;target BIGINT;frozen JSONB;
BEGIN
 IF p_tier IS NULL OR p_tier NOT IN ('body_details','body_materials') OR p_after IS NULL OR p_after<0
 OR p_scan IS NULL OR p_scan NOT BETWEEN 1 AND 1000 OR p_systems IS NULL OR p_systems NOT BETWEEN 1 AND 100
 OR p_rows IS NULL OR p_rows NOT BETWEEN 1 AND 250000 OR p_probe IS NULL OR p_probe NOT BETWEEN p_rows AND 1000000
 OR p_bytes IS NULL OR p_bytes NOT BETWEEN 1 AND 4294967296 OR p_age IS NULL OR p_age NOT BETWEEN 0 AND 315360000
 THEN RAISE EXCEPTION 'invalid bounded watermark selection';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 policy:=edda_cache.service_policy();SELECT revision INTO STRICT policy_revision FROM edda_cache.policy WHERE singleton;
 SELECT * INTO i FROM edda_cache.interest WHERE commander_id=policy->>'commander_id';
 IF i.commander_id IS NULL OR i.pending_generation IS NOT NULL OR i.projection->'confirmed_position'='null'::jsonb
 THEN RETURN jsonb_build_object('status','protection_unavailable','reason',CASE WHEN i.pending_generation IS NOT NULL THEN 'interest_generation_reconciliation_required' ELSE 'confirmed_interest_unknown' END,'dry_run',true,'plan',NULL,'automatic_execution',false);END IF;
 when_seen:=(i.projection->>'observed_at')::timestamptz;
 IF coalesce((i.projection->>'transport_gap')::boolean,true) OR when_seen IS NULL OR NOT isfinite(when_seen)
 OR when_seen>clock_timestamp() OR when_seen<clock_timestamp()-(policy->>'stale_after_seconds')::integer*interval '1 second'
 THEN RETURN jsonb_build_object('status','protection_unavailable','reason','confirmed_interest_stale_or_gapped','dry_run',true,'plan',NULL,'automatic_execution',false);END IF;
 r:=edda_ingestion.watermark_resource_snapshot();
 IF r->>'measurement_scope' IS DISTINCT FROM 'same_host_attested_single_volume' OR r->>'reason' NOT IN ('resource_available','resource_database_high','resource_pressure_latched')
 THEN RETURN jsonb_build_object('status','resource_unavailable','reason',r->>'reason','resources',r,'dry_run',true,'plan',NULL,'automatic_execution',false);END IF;
 target:=(r->>'target_to_low_bytes')::bigint;
 IF target IS NULL OR target<=0 OR NOT(coalesce((r->>'pressure_latched')::boolean,false) OR (r->>'database_bytes')::bigint>=(r->>'high_database_bytes')::bigint)
 THEN RETURN jsonb_build_object('status','no_database_reclaim_target','resources',r,'dry_run',true,'plan',NULL,'automatic_execution',false);END IF;
 protection:=edda_cache.refresh_protection();
 IF NOT coalesce((protection->>'complete')::boolean,false) THEN RETURN jsonb_build_object('status','protection_unavailable','reason',protection->>'reason','dry_run',true,'plan',NULL,'automatic_execution',false);END IF;
 generation:=(protection->>'catalog_generation')::bigint;guard:=(protection->>'protection_revision')::bigint;
 center:=ARRAY[(i.projection->'confirmed_position'->>'x')::float8,(i.projection->'confirmed_position'->>'y')::float8,(i.projection->'confirmed_position'->>'z')::float8];
 result:=edda_retention.select_watermark_plan(p_tier,p_after,p_scan,p_systems,p_rows,p_probe,p_bytes,target,p_age,center,generation,guard,policy->>'version');
 after_resource:=edda_ingestion.watermark_resource_snapshot();
 IF after_resource->>'measurement_scope' IS DISTINCT FROM 'same_host_attested_single_volume'
 OR after_resource->>'reason' NOT IN ('resource_available','resource_database_high','resource_pressure_latched')
 OR (after_resource->'policy_revision',after_resource->'observed_at',after_resource->'pg_started_at') IS DISTINCT FROM (r->'policy_revision',r->'observed_at',r->'pg_started_at')
 THEN RAISE EXCEPTION 'resource evidence changed or expired during watermark planning';END IF;
 IF result->>'status'='planned' THEN
  frozen:=jsonb_build_object('schema_version',1,'ranking_version','source-age-distance-v1','policy_revision',policy_revision,'policy',policy,
   'interest_revision',i.revision,'interest',i.projection,'resources',r,
   'limits',jsonb_build_object('after_system_id',p_after,'max_examined_systems',p_scan,'max_selected_systems',p_systems,'max_selected_rows',p_rows,'max_probe_rows',p_probe,'max_logical_tuple_bytes',p_bytes,'minimum_source_age_seconds',p_age),
   'selection',result);
  INSERT INTO edda_cache.watermark_plan VALUES(result->'plan'->>'plan_id',frozen);
 END IF;
 RETURN result||jsonb_build_object('resources',r,'target_to_low_bytes',target,'policy_revision',policy_revision,'interest_revision',i.revision,
 'dry_run',true,'automatic_execution',false,'physical_reclaim_bytes',NULL,'physical_reclaim_evidence','affected tuple cost is not filesystem recovery; require a new observation','permanent_identities_preserved',true);
END $$;

-- Same OID/ACL: preserve explicit-ID plans while adding frozen resource checks
-- only for plans issued by the selector. Runtime cannot remove the metadata.
CREATE FUNCTION edda_retention.completed_eviction(p_id UUID,p_generation BIGINT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE p edda_retention.eviction_plan%ROWTYPE;
BEGIN
 IF p_id IS NULL OR p_generation IS NULL OR p_generation<0 THEN RAISE EXCEPTION 'invalid eviction plan reference';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO STRICT p FROM edda_retention.eviction_plan WHERE id=p_id::text;
 IF p.catalog_generation<>p_generation THEN RAISE EXCEPTION 'plan generation argument mismatch';END IF;
 IF p.state='complete' THEN
  RETURN jsonb_build_object('plan_id',p_id::text,'already_complete',true,'affected_rows',p.affected_rows,'catalog_generation',p.resulting_generation);
 END IF;
 RETURN NULL;
END $$;

CREATE OR REPLACE FUNCTION edda_cache.execute_saved_plan(p_id UUID,p_generation BIGINT) RETURNS JSONB
LANGUAGE plpgsql SECURITY DEFINER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' SET TimeZone='UTC' AS $$
DECLARE policy JSONB;f JSONB;r JSONB;i edda_cache.interest%ROWTYPE;revision BIGINT;completed JSONB;
BEGIN
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);policy:=edda_cache.service_policy();
 IF NOT(policy->>'allow_eviction')::boolean THEN RAISE EXCEPTION 'cache eviction is disabled by policy';END IF;
 SELECT * INTO i FROM edda_cache.interest WHERE commander_id=policy->>'commander_id';
 IF i.pending_generation IS NOT NULL THEN RAISE EXCEPTION 'interest generation reconciliation required; eviction refused';END IF;
 completed:=edda_retention.completed_eviction(p_id,p_generation);
 IF completed IS NOT NULL THEN RETURN completed;END IF;
 SELECT frozen INTO f FROM edda_cache.watermark_plan WHERE plan_id=p_id::text;
 IF FOUND THEN
  SELECT p.revision INTO STRICT revision FROM edda_cache.policy p WHERE singleton;
  IF revision<>(f->>'policy_revision')::bigint OR policy IS DISTINCT FROM f->'policy'
   OR i.revision IS DISTINCT FROM (f->>'interest_revision')::bigint OR i.projection IS DISTINCT FROM f->'interest'
   OR (i.projection->>'observed_at')::timestamptz<clock_timestamp()-(policy->>'stale_after_seconds')::integer*interval '1 second'
  THEN RAISE EXCEPTION 'frozen watermark policy or interest changed/stale; replan';END IF;
  r:=edda_ingestion.watermark_resource_snapshot();
  IF r->>'measurement_scope' IS DISTINCT FROM 'same_host_attested_single_volume' OR r->>'reason' NOT IN ('resource_available','resource_database_high','resource_pressure_latched')
   OR (r->'policy_revision',r->'observed_at',r->'pg_started_at') IS DISTINCT FROM (f->'resources'->'policy_revision',f->'resources'->'observed_at',f->'resources'->'pg_started_at')
  THEN RAISE EXCEPTION 'frozen watermark resource evidence changed/stale; replan';END IF;
 END IF;
 RETURN edda_retention.execute_eviction(p_id,p_generation);
END $$;

REVOKE ALL ON edda_cache.watermark_plan FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_ingestion.watermark_resource_snapshot(),edda_retention.completed_eviction(UUID,BIGINT),edda_retention.select_watermark_plan(TEXT,BIGINT,INTEGER,INTEGER,INTEGER,INTEGER,BIGINT,BIGINT,INTEGER,FLOAT8[],BIGINT,BIGINT,TEXT),edda_cache.select_watermark_plan(TEXT,BIGINT,INTEGER,INTEGER,INTEGER,INTEGER,BIGINT,INTEGER) FROM PUBLIC;

-- A bound upgrade assigns only the new objects and narrowly grants their new
-- ports. Existing ownership/ACLs are never repaired here. Fresh setup delegates
-- all owner/capability establishment to runtime configure_roles.
DO $$
DECLARE binding JSONB;binding_version INTEGER;schema_name TEXT;owner_name TEXT;owner_id OID;cache_name TEXT;role_names TEXT[];
BEGIN
 IF pg_catalog.to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
  SELECT version,roles INTO binding_version,binding FROM edda_runtime.role_binding WHERE singleton;
  IF FOUND THEN
   IF binding_version<>1 THEN RAISE EXCEPTION 'unsupported bound watermark profile';END IF;
   role_names:=ARRAY[binding->>'catalog_owner',binding->>'ingestion_owner',binding->>'cache_owner',binding->>'cache_runtime',binding->>'importer_runtime',binding->>'public_reader'];
   IF (SELECT count(DISTINCT name) FROM unnest(role_names) name)<>6 THEN RAISE EXCEPTION 'bound watermark identities must remain distinct';END IF;
   FOREACH schema_name IN ARRAY ARRAY['edda_catalog','edda_ingestion','edda_cache'] LOOP
    owner_name:=binding->>CASE schema_name WHEN 'edda_catalog' THEN 'catalog_owner' WHEN 'edda_ingestion' THEN 'ingestion_owner' ELSE 'cache_owner' END;
    IF owner_name IS NULL OR owner_name!~'^edda_[a-z0-9_]*$' OR length(owner_name)>63 THEN RAISE EXCEPTION 'unsafe bound watermark owner';END IF;
    SELECT oid INTO owner_id FROM pg_catalog.pg_roles WHERE rolname=owner_name AND NOT(rolcanlogin OR rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls);
    IF owner_id IS NULL OR EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE roleid=owner_id OR member=owner_id) OR NOT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname=schema_name AND nspowner=owner_id) THEN RAISE EXCEPTION 'bound watermark owner must remain isolated and own its schema';END IF;
   END LOOP;
   IF NOT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='edda_retention' AND nspowner=(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=binding->>'catalog_owner')) THEN RAISE EXCEPTION 'bound watermark catalog owner must own retention schema';END IF;
   cache_name:=binding->>'cache_runtime';
   IF cache_name IS NULL OR cache_name!~'^edda_[a-z0-9_]*$' OR length(cache_name)>63 OR NOT EXISTS(SELECT 1 FROM pg_catalog.pg_roles WHERE rolname=cache_name AND NOT(rolcanlogin OR rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls)) OR cache_name IN(binding->>'catalog_owner',binding->>'ingestion_owner',binding->>'cache_owner') THEN RAISE EXCEPTION 'unsafe bound watermark capability';END IF;
   IF EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE member=(SELECT oid FROM pg_catalog.pg_roles WHERE rolname=cache_name)) THEN RAISE EXCEPTION 'bound watermark capability has unrelated inherited roles';END IF;
   EXECUTE format('ALTER FUNCTION edda_retention.select_watermark_plan(text,bigint,integer,integer,integer,integer,bigint,bigint,integer,float8[],bigint,bigint,text) OWNER TO %I',binding->>'catalog_owner');
   EXECUTE format('ALTER FUNCTION edda_retention.completed_eviction(uuid,bigint) OWNER TO %I',binding->>'catalog_owner');
   EXECUTE format('ALTER FUNCTION edda_ingestion.watermark_resource_snapshot() OWNER TO %I',binding->>'ingestion_owner');
   EXECUTE format('ALTER FUNCTION edda_cache.select_watermark_plan(text,bigint,integer,integer,integer,integer,bigint,integer) OWNER TO %I',binding->>'cache_owner');
   EXECUTE format('ALTER TABLE edda_cache.watermark_plan OWNER TO %I',binding->>'cache_owner');
   EXECUTE format('GRANT EXECUTE ON FUNCTION edda_retention.select_watermark_plan(text,bigint,integer,integer,integer,integer,bigint,bigint,integer,float8[],bigint,bigint,text),edda_retention.completed_eviction(uuid,bigint),edda_ingestion.watermark_resource_snapshot() TO %I',binding->>'cache_owner');
   EXECUTE format('GRANT EXECUTE ON FUNCTION edda_cache.select_watermark_plan(text,bigint,integer,integer,integer,integer,bigint,integer) TO %I',cache_name);
  END IF;
 END IF;
END $$;
