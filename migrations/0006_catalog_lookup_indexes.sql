-- Owner: edda-catalog. Keep point lookups off full public-observation scans.
CREATE INDEX system_canonical_name_lookup ON edda_catalog.system_catalog(lower(canonical_name));
CREATE INDEX body_observation_identity_lookup ON edda_catalog.body_observation(body_id,observed_at DESC NULLS LAST,artifact_key);
CREATE INDEX body_material_identity_lookup ON edda_catalog.body_material_observation(body_id,material_key);
CREATE INDEX unresolved_provider_identity_lookup ON edda_catalog.unresolved_public_entity(provider_id) WHERE resolved_system_id IS NULL;
CREATE INDEX system_identity_evidence_lookup ON edda_catalog.system_identity_observation(system_id,observed_at DESC NULLS LAST);
CREATE INDEX body_identity_evidence_lookup ON edda_catalog.body_identity_observation(body_id,observed_at DESC NULLS LAST);
