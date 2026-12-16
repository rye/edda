-- A search for a commodity passes most of its offers, because the station is too
-- far away. With the quantity and the station in the index it reads those without
-- the table, where every offer is on a page of its own. Most offers have nothing to
-- sell or need nothing, and have the lowest prices, so they are left out. These
-- replace the indexes that had them, also those of a migration 0083 that was
-- withdrawn. Each statement runs on its own, so that none locks out writers.
CREATE INDEX CONCURRENTLY IF NOT EXISTS market_wanted ON galaxy.market (commodity_id, sell_price)
	INCLUDE (demand, station_id) WHERE sell_price > 0 AND demand > 0;
CREATE INDEX CONCURRENTLY IF NOT EXISTS market_in_stock ON galaxy.market (commodity_id, buy_price)
	INCLUDE (supply, station_id) WHERE buy_price > 0 AND supply > 0;
DROP INDEX CONCURRENTLY IF EXISTS galaxy.market_sell;
DROP INDEX CONCURRENTLY IF EXISTS galaxy.market_buy;
DROP INDEX CONCURRENTLY IF EXISTS galaxy.market_demand;
DROP INDEX CONCURRENTLY IF EXISTS galaxy.market_supply;
