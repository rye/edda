-- Separate optional immutable profile. Existing six service identities remain
-- unchanged. Runtime operator composition supplies four distinct NOLOGIN roles.
CREATE TABLE edda_commander.role_binding (
 singleton BOOLEAN PRIMARY KEY CHECK(singleton),version INTEGER NOT NULL CHECK(version=1),
 profile_id UUID NOT NULL REFERENCES edda_commander.profile(id),
 roles JSONB NOT NULL CHECK(jsonb_typeof(roles)='object' AND octet_length(roles::text)<=8192),
 configured_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
CREATE FUNCTION edda_commander.configuration_status() RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT jsonb_build_object('version',b.version,'profile_id',p.id,'commander_id',p.commander_id,'roles',b.roles,'checkpoint_bounds',p.checkpoint_bounds,'bootstrap_complete',s.bootstrap_complete,'active_generation',s.active_generation,'active_parser_version',g.parser_version,'active_reducer_version',g.reducer_version)
 FROM edda_commander.role_binding b JOIN edda_commander.profile p ON p.id=b.profile_id LEFT JOIN edda_commander.progress s ON s.profile_id=p.id LEFT JOIN edda_commander.generation g ON g.id=s.active_generation WHERE b.singleton AND p.singleton
$$;
CREATE FUNCTION edda_commander.ingest_profile() RETURNS JSONB
LANGUAGE sql SECURITY DEFINER SET search_path=pg_catalog,pg_temp AS $$
 SELECT p.configuration FROM edda_commander.profile p JOIN edda_commander.role_binding b ON b.profile_id=p.id WHERE p.singleton AND b.singleton
$$;
REVOKE ALL ON edda_commander.role_binding FROM PUBLIC;
REVOKE ALL ON FUNCTION edda_commander.configuration_status(),edda_commander.ingest_profile() FROM PUBLIC;
