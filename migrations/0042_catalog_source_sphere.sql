-- A row certifies a completed, located, quarantine-free sphere selection
-- with both projection families. The owner loader records it on first import.
CREATE TABLE edda_catalog.source_sphere (
	artifact_key text PRIMARY KEY REFERENCES edda_catalog.source_artifact(artifact_key),
	x_ly double precision NOT NULL CHECK (abs(x_ly) < 'Infinity'::double precision),
	y_ly double precision NOT NULL CHECK (abs(y_ly) < 'Infinity'::double precision),
	z_ly double precision NOT NULL CHECK (abs(z_ly) < 'Infinity'::double precision),
	radius_ly double precision NOT NULL CHECK (radius_ly >= 0 AND radius_ly < 'Infinity'::double precision),
	systems_scanned bigint NOT NULL CHECK (systems_scanned >= 0),
	systems_selected bigint NOT NULL CHECK (systems_selected BETWEEN 0 AND systems_scanned)
);

-- Strip inherited default ACL entries, including any operator-defined reader
-- grants. No managed or legacy reader setup grants access to this table.
REVOKE ALL ON edda_catalog.source_sphere FROM PUBLIC;
DO $$
DECLARE
	grantee_name name;
	artifact_owner name;
BEGIN
	FOR grantee_name IN
		SELECT DISTINCT r.rolname FROM pg_catalog.pg_class c
		CROSS JOIN LATERAL pg_catalog.aclexplode(c.relacl) a
		JOIN pg_catalog.pg_roles r ON r.oid=a.grantee
		WHERE c.oid='edda_catalog.source_sphere'::regclass AND a.grantee<>c.relowner
	LOOP
		EXECUTE pg_catalog.format('REVOKE ALL ON edda_catalog.source_sphere FROM %I CASCADE', grantee_name);
	END LOOP;
	-- An operator can run this migration after managed catalog ownership
	-- has already been assigned. Match the owner of the parent relation.
	SELECT pg_catalog.pg_get_userbyid(relowner) INTO STRICT artifact_owner
	FROM pg_catalog.pg_class WHERE oid='edda_catalog.source_artifact'::regclass;
	IF artifact_owner <> CURRENT_USER THEN
		EXECUTE pg_catalog.format('ALTER TABLE edda_catalog.source_sphere OWNER TO %I', artifact_owner);
	END IF;
END $$;
