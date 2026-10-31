-- Owner: operator/migrator. Role names are not credentials. Services can read
-- the bound capability names but cannot alter grants or this binding.
CREATE SCHEMA edda_runtime;
CREATE TABLE edda_runtime.role_binding (
 singleton BOOLEAN PRIMARY KEY DEFAULT true CHECK(singleton),
 version INTEGER NOT NULL CHECK(version=1),roles JSONB NOT NULL,
 configured_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp()
);
REVOKE ALL ON SCHEMA edda_runtime FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA edda_runtime FROM PUBLIC;
