-- Embedded operator-only catalog port, not a standalone maintenance script.
BEGIN;
SET LOCAL search_path=pg_catalog,pg_temp;
DO $$ BEGIN
    IF NOT EXISTS (SELECT 1 FROM pg_catalog.pg_roles WHERE rolname='edda_material_reader') THEN
        CREATE ROLE edda_material_reader LOGIN NOSUPERUSER NOCREATEDB NOCREATEROLE NOREPLICATION NOBYPASSRLS;
    END IF;
END $$;
GRANT USAGE ON SCHEMA edda_catalog, edda_read TO edda_material_reader;
GRANT SELECT ON edda_catalog.system_catalog, edda_catalog.system_positions,
    edda_catalog.system_source, edda_catalog.source_artifact,
    edda_catalog.body_catalog, edda_catalog.body_observation,
    edda_catalog.body_material_observation, edda_read.latest_body_observation,
    edda_catalog.catalog_state, edda_catalog.source_system_coverage,
    edda_catalog.system_name_alias, edda_catalog.system_provider_alias,
    edda_catalog.system_identity_observation, edda_catalog.position_selection,
    edda_catalog.body_identity_observation, edda_catalog.body_provider_alias,
    edda_catalog.material_definition, edda_catalog.unresolved_material_observation,
    edda_read.active_system_identity_observation, edda_read.active_body_identity_observation,
    edda_catalog.source_projection_activation, edda_read.unresolved_public_summary
    TO edda_material_reader;
-- No future-table/default privileges or private journal grants.
COMMIT;
