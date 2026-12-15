-- galaxy.system_name gave wrong letters to systems whose region is measured in
-- smaller cubes than theirs: inside the part about regions, "size" meant the
-- region's own column, not the size of the system's cube.
--
-- The same scheme as edda-galaxy-model/src/names.rs, which explains it.
CREATE OR REPLACE FUNCTION galaxy.system_name(address bigint, region smallint, name text) RETURNS text
LANGUAGE sql STABLE PARALLEL SAFE AS $$
	SELECT CASE WHEN $3 IS NOT NULL THEN $3 ELSE (
		SELECT prefix.name || ' '
			|| chr(65 + (cell % 26)::integer) || chr(65 + (cell / 26 % 26)::integer)
			|| '-' || chr(65 + (cell / 676 % 26)::integer)
			|| ' ' || chr(97 + cube_size)
			|| CASE WHEN cell / 17576 > 0 THEN (cell / 17576)::text || '-' ELSE '' END
			|| number::text
		FROM (SELECT ($1 & 7)::integer AS cube_size) AS a,
			LATERAL (SELECT
				$1 >> 3 & ((1 << 14 - cube_size) - 1) AS z,
				$1 >> 17 - cube_size & ((1 << 13 - cube_size) - 1) AS y,
				$1 >> 30 - 2 * cube_size & ((1 << 14 - cube_size) - 1) AS x,
				$1 >> 44 - 3 * cube_size & ((1::bigint << 11 + 3 * cube_size) - 1) AS number
			) AS b,
			LATERAL (
				SELECT s.name, s.x::bigint << 7 - cube_size AS x, s.y::bigint << 7 - cube_size AS y,
					s.z::bigint << 7 - cube_size AS z
				FROM galaxy.sector AS s
				WHERE $2 IS NULL AND s.x = b.x >> 7 - cube_size AND s.y = b.y >> 7 - cube_size
					AND s.z = b.z >> 7 - cube_size
				UNION ALL
				SELECT r.name, r.x >> cube_size - r.size, r.y >> cube_size - r.size, r.z >> cube_size - r.size
				FROM galaxy.region AS r WHERE r.id = $2
			) AS prefix,
			LATERAL (
				SELECT (b.x - prefix.x) + 128 * (b.y - prefix.y) + 16384 * (b.z - prefix.z) AS cell
			) AS c
	) END
$$;
