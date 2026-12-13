WITH incoming AS MATERIALIZED (
	SELECT * FROM jsonb_to_recordset($1) AS v(
		x float8, y float8, z float8, earth_masses float8, distance_to_arrival_ls float8,
		est_value_unmapped bigint, est_value_mapped bigint, observed_at timestamptz,
		source smallint, system_address text, body_id numeric, sub_type text, terraform_state text
	)
), removed AS (
	DELETE FROM edda_galaxy.body_value b USING incoming i
	WHERE b.system_address=i.system_address AND b.body_id=i.body_id
		AND i.est_value_mapped IS NULL AND i.observed_at >= b.observed_at
)
INSERT INTO edda_galaxy.body_value AS b
	(x,y,z,earth_masses,distance_to_arrival_ls,est_value_unmapped,est_value_mapped,
	 observed_at,source,system_address,body_id,sub_type,terraform_state)
SELECT x,y,z,earth_masses,distance_to_arrival_ls,est_value_unmapped,est_value_mapped,
	observed_at,source,system_address,body_id,sub_type,terraform_state
FROM incoming WHERE est_value_mapped IS NOT NULL
ORDER BY system_address COLLATE "C",body_id
ON CONFLICT (system_address,body_id) DO UPDATE SET
	x=excluded.x, y=excluded.y, z=excluded.z, earth_masses=excluded.earth_masses,
	distance_to_arrival_ls=excluded.distance_to_arrival_ls,
	est_value_unmapped=excluded.est_value_unmapped, est_value_mapped=excluded.est_value_mapped,
	observed_at=excluded.observed_at,
	source=CASE WHEN b.observed_at=excluded.observed_at THEN greatest(b.source,excluded.source)
		ELSE excluded.source END,
	sub_type=excluded.sub_type, terraform_state=excluded.terraform_state
WHERE excluded.observed_at >= b.observed_at
	AND (b.x,b.y,b.z,b.earth_masses,b.distance_to_arrival_ls,b.est_value_unmapped,b.est_value_mapped,
		b.observed_at,b.source,b.sub_type,b.terraform_state)
	IS DISTINCT FROM
		(excluded.x,excluded.y,excluded.z,excluded.earth_masses,excluded.distance_to_arrival_ls,
		 excluded.est_value_unmapped,excluded.est_value_mapped,excluded.observed_at,
		 CASE WHEN b.observed_at=excluded.observed_at THEN greatest(b.source,excluded.source)
			ELSE excluded.source END,
		 excluded.sub_type,excluded.terraform_state)
