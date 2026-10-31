-- Owner: edda-catalog. Selection geometry, labels and local paths are private
-- operational metadata, even when the selected observations are public.
CREATE OR REPLACE FUNCTION edda_catalog.public_source_manifest(m JSONB) RETURNS JSONB
LANGUAGE sql IMMUTABLE SET search_path=pg_catalog AS $function$
WITH safe AS (
 SELECT coalesce(jsonb_object_agg(key,value),'{}'::jsonb) AS value
 FROM jsonb_each(CASE WHEN jsonb_typeof(m)='object' THEN m ELSE '{}'::jsonb END)
 WHERE (key IN ('source_sha256','output_sha256','public_system_sha256') AND jsonb_typeof(value)='string' AND value#>>'{}' ~ '^[a-fA-F0-9]{64}$')
 OR (key='source' AND value IN ('"edsm"'::jsonb,'"spansh"'::jsonb))
 OR (key IN ('format_version','normalizer_revision','source_bytes','output_bytes','systems_scanned','systems_selected','systems_located','systems_unlocated','bodies_selected') AND jsonb_typeof(value)='number' AND value::text ~ '^[0-9]{1,20}$')
 OR (key IN ('source_scan_complete','gzip_integrity_checked') AND jsonb_typeof(value)='boolean')
 OR (key='projection_families' AND CASE WHEN jsonb_typeof(value)='array' THEN jsonb_array_length(value) BETWEEN 1 AND 2 AND value <@ '["system","body"]'::jsonb ELSE false END)
), acquisition AS (
 SELECT coalesce(jsonb_object_agg(key,value),'{}'::jsonb) AS value
 FROM jsonb_each(CASE WHEN jsonb_typeof(m->'regional_acquisition')='object' THEN m->'regional_acquisition' ELSE '{}'::jsonb END)
 WHERE (key='method' AND value='"edsm_public_api"'::jsonb)
 OR (key='selected_systems' AND jsonb_typeof(value)='number' AND value::text ~ '^[0-9]{1,20}$')
 OR (key='selection_truncated' AND jsonb_typeof(value)='boolean')
 OR (key='retrieved_at' AND jsonb_typeof(value)='string' AND length(value#>>'{}')<=64 AND value#>>'{}' ~ '^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}([.][0-9]{1,9})?(Z|[+-][0-9]{2}:[0-9]{2})$')
)
SELECT safe.value || jsonb_build_object('public_manifest_version',1,'coverage',jsonb_build_object('status','partial','reason','retained public source fields only; no geographic completeness claim'))
 || CASE WHEN acquisition.value='{}'::jsonb THEN '{}'::jsonb ELSE jsonb_build_object('regional_acquisition',acquisition.value) END
FROM safe,acquisition
$function$;
REVOKE ALL ON FUNCTION edda_catalog.public_source_manifest(JSONB) FROM PUBLIC;
WITH changed AS (
 UPDATE edda_catalog.source_artifact SET manifest=edda_catalog.public_source_manifest(manifest)
 WHERE manifest IS DISTINCT FROM edda_catalog.public_source_manifest(manifest) RETURNING artifact_key
)
UPDATE edda_catalog.catalog_state SET generation=generation+1 WHERE singleton AND EXISTS(SELECT 1 FROM changed);
ALTER TABLE edda_catalog.source_artifact ADD CONSTRAINT public_manifest_only CHECK(manifest=edda_catalog.public_source_manifest(manifest));
