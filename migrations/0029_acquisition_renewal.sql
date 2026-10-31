-- Owner: edda-ingestion. Operator-only renewable commitments; no new runtime
-- grants, larger byte limits, history, automatic token recreation or clock mocks.
ALTER TABLE edda_ingestion.resource_reservation
 ADD COLUMN renewal_policy_revision BIGINT,
 ADD COLUMN overall_deadline TIMESTAMPTZ,
 ADD COLUMN renewal_ttl_seconds INTEGER,
 ADD COLUMN renewal_observed_at TIMESTAMPTZ,
 ADD COLUMN renewal_fence BIGINT NOT NULL DEFAULT 0 CHECK(renewal_fence>=0),
 ADD CONSTRAINT bounded_resource_renewal CHECK (
  (renewal_policy_revision IS NULL AND overall_deadline IS NULL AND renewal_ttl_seconds IS NULL AND renewal_observed_at IS NULL AND renewal_fence=0)
  OR (renewal_policy_revision IS NOT NULL AND renewal_policy_revision>0 AND overall_deadline IS NOT NULL AND isfinite(overall_deadline)
   AND overall_deadline>created_at AND overall_deadline<=created_at+interval '86400 seconds'
   AND expires_at<=overall_deadline AND renewal_ttl_seconds IS NOT NULL AND renewal_ttl_seconds BETWEEN 1 AND 300
   AND renewal_observed_at IS NOT NULL AND isfinite(renewal_observed_at))
 );

CREATE FUNCTION edda_ingestion.reserve_renewable_resources(p_bytes BIGINT,p_seconds INTEGER,p_overall_seconds INTEGER,p_policy BIGINT) RETURNS JSONB
LANGUAGE plpgsql SECURITY INVOKER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE r JSONB;token UUID;observed TIMESTAMPTZ;
BEGIN
 IF NOT coalesce((SELECT bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r WHERE r.rolname IN(current_user,session_user)),false) THEN RAISE EXCEPTION 'renewable acquisition requires current and session operator';END IF;
 IF p_seconds IS NULL OR p_overall_seconds IS NULL OR p_policy IS NULL OR p_seconds NOT BETWEEN 1 AND 300 OR p_overall_seconds NOT BETWEEN p_seconds AND 86400 OR p_policy<1 THEN RAISE EXCEPTION 'invalid bounded renewable acquisition';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 IF NOT EXISTS(SELECT 1 FROM edda_ingestion.resource_policy WHERE singleton AND revision=p_policy) THEN RETURN jsonb_build_object('allowed',false,'reason','resource_policy_changed');END IF;
 r:=edda_ingestion.reserve_resources(p_bytes,p_seconds);
 IF r->'allowed' IS DISTINCT FROM 'true'::jsonb THEN RETURN r;END IF;
 token:=(r->>'reservation_id')::uuid;
 SELECT observed_at INTO STRICT observed FROM edda_ingestion.resource_observation WHERE singleton;
 UPDATE edda_ingestion.resource_reservation SET renewal_policy_revision=p_policy,overall_deadline=created_at+p_overall_seconds*interval '1 second',renewal_ttl_seconds=p_seconds,renewal_observed_at=observed WHERE id=token;
 RETURN r||jsonb_build_object('renewable',true,'renewal_fence',0,'overall_seconds',p_overall_seconds);
END $$;

CREATE FUNCTION edda_ingestion.renew_resources(p_id UUID,p_fence BIGINT,p_policy BIGINT) RETURNS JSONB
LANGUAGE plpgsql SECURITY INVOKER SET search_path=pg_catalog,pg_temp SET lock_timeout='2s' AS $$
DECLARE item edda_ingestion.resource_reservation%ROWTYPE;r JSONB;observed TIMESTAMPTZ;next_expiry TIMESTAMPTZ;
BEGIN
 IF NOT coalesce((SELECT bool_and(r.rolsuper OR pg_catalog.pg_has_role(r.oid,'pg_database_owner','MEMBER')) FROM pg_catalog.pg_roles r WHERE r.rolname IN(current_user,session_user)),false) THEN RAISE EXCEPTION 'resource renewal requires current and session operator';END IF;
 IF p_id IS NULL OR p_fence IS NULL OR p_fence NOT BETWEEN 0 AND 9223372036854775806 OR p_policy IS NULL OR p_policy<1 THEN RAISE EXCEPTION 'invalid bounded renewal identity';END IF;
 PERFORM pg_catalog.pg_advisory_xact_lock(734781940::pg_catalog.int8);
 SELECT * INTO item FROM edda_ingestion.resource_reservation WHERE id=p_id FOR UPDATE;
 IF NOT FOUND OR item.renewal_policy_revision IS NULL THEN RETURN jsonb_build_object('allowed',false,'reason','resource_renewal_unknown');END IF;
 IF item.expires_at<=clock_timestamp() OR item.overall_deadline<=clock_timestamp() THEN RETURN jsonb_build_object('allowed',false,'reason','resource_renewal_expired');END IF;
 IF item.renewal_fence<>p_fence THEN RETURN jsonb_build_object('allowed',false,'reason','resource_renewal_fence_changed');END IF;
 IF item.renewal_policy_revision<>p_policy OR NOT EXISTS(SELECT 1 FROM edda_ingestion.resource_policy WHERE singleton AND revision=p_policy) THEN RETURN jsonb_build_object('allowed',false,'reason','resource_policy_changed');END IF;
 SELECT observed_at INTO observed FROM edda_ingestion.resource_observation WHERE singleton;
 IF observed IS NULL OR observed<=item.renewal_observed_at THEN RETURN jsonb_build_object('allowed',false,'reason','resource_renewal_requires_new_observation');END IF;
 r:=edda_ingestion.resource_admission(0,0,0);
 IF r->'allowed' IS DISTINCT FROM 'true'::jsonb THEN RETURN r;END IF;
 -- Recheck the old lease after admission. A slow audit never resurrects it.
 IF item.expires_at<=clock_timestamp() OR item.overall_deadline<=clock_timestamp() THEN RETURN jsonb_build_object('allowed',false,'reason','resource_renewal_expired');END IF;
 next_expiry:=least(clock_timestamp()+item.renewal_ttl_seconds*interval '1 second',item.overall_deadline);
 IF next_expiry<=item.expires_at THEN RETURN r||jsonb_build_object('renewable',true,'renewal_fence',item.renewal_fence,'extended',false);END IF;
 UPDATE edda_ingestion.resource_reservation SET expires_at=next_expiry,renewal_fence=renewal_fence+1,renewal_observed_at=observed WHERE id=p_id;
 RETURN r||jsonb_build_object('renewable',true,'renewal_fence',item.renewal_fence+1,'extended',true);
END $$;
REVOKE ALL ON FUNCTION edda_ingestion.reserve_renewable_resources(BIGINT,INTEGER,INTEGER,BIGINT),edda_ingestion.renew_resources(UUID,BIGINT,BIGINT) FROM PUBLIC;
-- An existing bound profile may migrate29 before its next setup audit. Assign
-- only these newly created objects to its immutable scoped owner; never repair
-- old ownership/grants or enroll a login while applying a migration.
DO $$ DECLARE owner_name TEXT;owner_id OID;binding_version INTEGER;BEGIN
 IF pg_catalog.to_regclass('edda_runtime.role_binding') IS NOT NULL THEN
  SELECT version,roles->>'ingestion_owner' INTO binding_version,owner_name FROM edda_runtime.role_binding WHERE singleton;
  IF FOUND THEN
   IF binding_version<>1 OR owner_name IS NULL OR owner_name!~'^edda_[a-z0-9_]*$' OR pg_catalog.length(owner_name)>63 THEN RAISE EXCEPTION 'unsafe bound acquisition owner';END IF;
   SELECT oid INTO owner_id FROM pg_catalog.pg_roles WHERE rolname=owner_name AND NOT(rolcanlogin OR rolsuper OR rolcreatedb OR rolcreaterole OR rolreplication OR rolbypassrls);
   IF owner_id IS NULL OR EXISTS(SELECT 1 FROM pg_catalog.pg_auth_members WHERE roleid=owner_id OR member=owner_id) OR NOT EXISTS(SELECT 1 FROM pg_catalog.pg_namespace WHERE nspname='edda_ingestion' AND nspowner=owner_id) THEN RAISE EXCEPTION 'bound acquisition owner must remain isolated and own ingestion schema';END IF;
   EXECUTE pg_catalog.format('ALTER FUNCTION edda_ingestion.reserve_renewable_resources(bigint,integer,integer,bigint) OWNER TO %I',owner_name);
   EXECUTE pg_catalog.format('ALTER FUNCTION edda_ingestion.renew_resources(uuid,bigint,bigint) OWNER TO %I',owner_name);
  END IF;
 END IF;
END $$;
