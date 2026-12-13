|| CASE WHEN $13::boolean THEN
	jsonb_build_object('sell_price',commodity->'sellPrice','demand',commodity->'demand')
	|| CASE WHEN jsonb_typeof(commodity->'meanPrice') = 'number'
		THEN jsonb_build_object('mean_price',commodity->'meanPrice') ELSE '{}'::jsonb END
	|| CASE WHEN $14::text IS NOT NULL
		THEN jsonb_build_object('demand_covers',commodity->'demand' >= to_jsonb($14::text::numeric))
		ELSE '{}'::jsonb END
	ELSE '{}'::jsonb END
