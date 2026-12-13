CREATE INDEX CONCURRENTLY galaxy_system_prefix ON edda_galaxy.entity
	(lower(data->>'name') text_pattern_ops)
	WHERE world = 'live' AND kind = 'system';

CREATE INDEX CONCURRENTLY galaxy_system_xz ON edda_galaxy.entity USING gist
	(point((data->'coords'->>0)::float8, (data->'coords'->>2)::float8))
	WHERE world = 'live' AND kind = 'system';
