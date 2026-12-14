-- Stations within $6 light years that list symbol $2, nearest first, with its
-- price and quantity if the kind has them. $8 chooses where to start: at the few
-- stations with the symbol, or at the nearby systems.
-- OFFSET 0 keeps each lookup tied to the row that it belongs to.
WITH listed AS MATERIALIZED (
	SELECT st.key,st.data->>'name' AS name,st.data->>'type' AS type,
		st.data->'position'->>'system' AS system_name,
		st.data->'position'->>'systemAddress' AS system_address,k.observed_at
	FROM (
		SELECT market_id,observed_at FROM edda_galaxy.station_stock
		WHERE $8 AND kind=$1 AND symbols @> ARRAY[$2]
		OFFSET 0
	) k
	CROSS JOIN LATERAL (
		SELECT key,data FROM edda_galaxy.entity
		WHERE world='live' AND kind='station' AND key=k.market_id
		OFFSET 0
	) st
), nearby AS MATERIALIZED (
	SELECT key,data->>'name' AS name,data->'coords' AS coords FROM edda_galaxy.entity
	WHERE NOT $8 AND world='live' AND kind='system' AND data ? 'coords'
		AND point((data->'coords'->>0)::float8,(data->'coords'->>2)::float8)
			<@ box(point($3-$6,$5-$6),point($3+$6,$5+$6))
		AND (data->'coords'->>1)::float8 BETWEEN $4-$6 AND $4+$6
), stations AS (
	-- A position without an address is usable only if one system has the name.
	SELECT l.key AS market_id,l.name,l.type,l.observed_at,
		s.key AS system_address,s.name AS system_name,s.coords
	FROM listed l
	CROSS JOIN LATERAL (
		SELECT key,data->>'name' AS name,data->'coords' AS coords FROM edda_galaxy.entity
		WHERE world='live' AND kind='system' AND key=l.system_address AND data ? 'coords'
		UNION ALL
		SELECT min(key),min(data->>'name'),(array_agg(data->'coords'))[1] FROM (
			SELECT key,data FROM edda_galaxy.entity
			WHERE l.system_address IS NULL AND world='live' AND kind='system'
				AND data->>'name'=l.system_name
			LIMIT 2
		) named
		HAVING count(*)=1 AND bool_and(data ? 'coords')
	) s
	UNION ALL
	SELECT st.key,st.data->>'name',st.data->>'type',k.observed_at,s.key,s.name,s.coords
	FROM nearby s
	CROSS JOIN LATERAL (
		SELECT key,data FROM edda_galaxy.entity
		WHERE world='live' AND kind='station' AND data->'position'->>'systemAddress'=s.key
		UNION ALL
		SELECT key,data FROM edda_galaxy.entity
		WHERE world='live' AND kind='station' AND data->'position'->>'system'=s.name
			AND NOT (data->'position' ? 'systemAddress')
			AND (SELECT count(*) FROM (
				SELECT FROM edda_galaxy.entity
				WHERE world='live' AND kind='system' AND data->>'name'=s.name LIMIT 2
			) named)=1
	) st
	CROSS JOIN LATERAL (
		SELECT observed_at FROM edda_galaxy.station_stock
		WHERE market_id=st.key AND kind=$1 AND symbols @> ARRAY[$2]
		OFFSET 0
	) k
), measured AS (
	SELECT *,sqrt(power((coords->>0)::float8-$3,2)+power((coords->>1)::float8-$4,2)
		+power((coords->>2)::float8-$5,2)) AS distance
	FROM stations
)
SELECT jsonb_build_object('market_id',market_id,'station_name',name,'station_type',type,
	'system_address',system_address,'system_name',system_name,'coords',coords,
	'distance_ly',distance,
	'observed_at',to_char(observed_at AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"'))
	|| coalesce((
		SELECT k.items->$2 FROM edda_galaxy.station_stock k
		WHERE k.market_id=measured.market_id AND k.kind=$1
	),'{}')
FROM measured WHERE distance<=$6
ORDER BY distance,system_address,market_id LIMIT $7
