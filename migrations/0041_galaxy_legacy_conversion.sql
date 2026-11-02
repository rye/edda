-- Lead-owned registration of the additive retained-conversion binding.
-- Historical rows remain unbound and must be revalidated before they can skip.
ALTER TABLE edda_galaxy_v1.conversion_progress
	ADD COLUMN conversion_binding bytea,
	ADD CONSTRAINT conversion_progress_binding_sha256 CHECK (
		conversion_binding IS NULL OR octet_length(conversion_binding) = 32
	);
