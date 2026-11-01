-- Run outside a transaction using edda_galaxy::migrate_online.
-- Index symbol strings only, never commodity values, stocks or prices.
CREATE INDEX CONCURRENTLY galaxy_station_commodity_keys ON edda_galaxy.entity
USING gin (jsonb_path_query_array(data, '$.market.commodities ? (@.type() == "object").keyvalue().key'::jsonpath) jsonb_ops)
WHERE world='live' AND kind='station';
