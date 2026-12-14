CREATE INDEX CONCURRENTLY galaxy_system_settled_xz ON edda_galaxy.entity USING gist
	(point((data->'coords'->>0)::float8, (data->'coords'->>2)::float8))
	WHERE world = 'live' AND kind = 'system'
		AND (data->'population' > '0'::jsonb OR data->>'allegiance' <> '');

CREATE INDEX CONCURRENTLY galaxy_system_described_xz ON edda_galaxy.entity USING gist
	(point((data->'coords'->>0)::float8, (data->'coords'->>2)::float8))
	WHERE world = 'live' AND kind = 'system'
		AND data ?| '{mainStarClass,bodyCount,population}'::text[];
