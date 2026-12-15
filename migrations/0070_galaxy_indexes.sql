-- Keys of the tables with the most rows, and indexes for searches. They are apart
-- from the tables because a first load builds them after the rows are in, which is
-- much faster than keeping them up to date meanwhile.
--
-- A search near a point reads the cells around it and then follows keys, so most
-- filters have no index of their own.
ALTER TABLE galaxy.system ADD PRIMARY KEY (address);
ALTER TABLE galaxy.body ADD PRIMARY KEY (system_address, body_id);
ALTER TABLE galaxy.ring ADD PRIMARY KEY (system_address, body_id, ordinal);
ALTER TABLE galaxy.body_signal ADD PRIMARY KEY (system_address, body_id, ring, signal);
ALTER TABLE galaxy.market ADD PRIMARY KEY (station_id, commodity_id);

CREATE INDEX system_cell ON galaxy.system (galaxy.cell(x, y, z));
CREATE INDEX system_populated_cell ON galaxy.system (galaxy.cell(x, y, z)) WHERE population > 0;
CREATE INDEX system_name ON galaxy.system (lower(name) text_pattern_ops) WHERE name IS NOT NULL;
CREATE INDEX system_faction_faction ON galaxy.system_faction (faction_id);
CREATE INDEX system_signal_kind ON galaxy.system_signal (kind);
CREATE INDEX body_signal_signal ON galaxy.body_signal (signal, system_address);
CREATE INDEX body_name ON galaxy.body (lower(name) text_pattern_ops) WHERE name IS NOT NULL;

CREATE INDEX station_system ON galaxy.station (system_address);
CREATE INDEX station_cell ON galaxy.station (galaxy.cell(x, y, z));
CREATE INDEX station_name ON galaxy.station (lower(name) text_pattern_ops);
CREATE INDEX station_services ON galaxy.station USING gin (services);
CREATE INDEX station_modules ON galaxy.station USING gin (modules);
CREATE INDEX station_ships ON galaxy.station USING gin (ships);

-- Prices change far less often than supply and demand, which have no index.
CREATE INDEX market_sell ON galaxy.market (commodity_id, sell_price) WHERE sell_price > 0;
CREATE INDEX market_buy ON galaxy.market (commodity_id, buy_price) WHERE buy_price > 0;
