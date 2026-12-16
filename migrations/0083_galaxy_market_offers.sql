-- A search for a commodity passes most of its offers, because the station is too
-- far away or has nothing left. With the quantity and the station in the index it
-- reads those without the table, where every offer is on a page of its own. They
-- replace the indexes without them. Each statement runs on its own, so that none
-- locks out writers.
CREATE INDEX CONCURRENTLY IF NOT EXISTS market_demand ON galaxy.market (commodity_id, sell_price)
	INCLUDE (demand, station_id) WHERE sell_price > 0;
CREATE INDEX CONCURRENTLY IF NOT EXISTS market_supply ON galaxy.market (commodity_id, buy_price)
	INCLUDE (supply, station_id) WHERE buy_price > 0;
DROP INDEX CONCURRENTLY IF EXISTS galaxy.market_sell;
DROP INDEX CONCURRENTLY IF EXISTS galaxy.market_buy;
