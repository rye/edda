-- What the game's codex calls an entry.
CREATE TABLE galaxy.codex_entry (
	id bigint PRIMARY KEY,
	name text,
	category text,
	subcategory text
);
COMMENT ON TABLE galaxy.codex_entry IS
	'Every reported entry of the codex by the ID that the game gives it, with the symbols of its name and categories.';

CREATE TABLE galaxy.codex_sighting (
	system_address bigint NOT NULL,
	entry_id bigint NOT NULL,
	first_seen_at timestamptz NOT NULL,
	last_seen_at timestamptz NOT NULL,
	body_id smallint,
	region smallint,
	UNIQUE NULLS NOT DISTINCT (system_address, entry_id, body_id)
);
COMMENT ON TABLE galaxy.codex_sighting IS
	'Where somebody logged an entry of the codex, such as an organism, an anomaly or a kind of star. Not a complete list for the system or body.';
COMMENT ON COLUMN galaxy.codex_sighting.body_id IS
	'NULL if the report did not name a body.';
COMMENT ON COLUMN galaxy.codex_sighting.region IS
	'The galactic region that the report gave: a codex_region of galaxy.term.';
CREATE INDEX codex_sighting_entry ON galaxy.codex_sighting (entry_id, region);

-- Messages that wait for a place. Any of the three values can end the wait.
CREATE TABLE galaxy.held_message (
	id uuid PRIMARY KEY,
	held_at timestamptz NOT NULL DEFAULT now(),
	system_address bigint,
	station_id bigint,
	is_ready boolean NOT NULL DEFAULT false,
	reason text NOT NULL,
	system_name text,
	message text NOT NULL,
	CHECK (num_nonnulls(system_address, station_id, system_name) > 0)
) WITH (autovacuum_vacuum_scale_factor = 0.05);
COMMENT ON TABLE galaxy.held_message IS
	'Messages about a system or station that is not stored yet. They are merged once it is, or deleted after some days.';
COMMENT ON COLUMN galaxy.held_message.id IS
	'The MD5 of the message, so that a repeated message is there once.';
COMMENT ON COLUMN galaxy.held_message.system_address IS
	'Merge the message when this system is stored.';
COMMENT ON COLUMN galaxy.held_message.station_id IS
	'Merge the message when the place of this station is stored.';
COMMENT ON COLUMN galaxy.held_message.system_name IS
	'Merge the message when a system with this name, in lower case, is stored.';
COMMENT ON COLUMN galaxy.held_message.is_ready IS
	'Whether the place was stored, so that the next merge takes the message.';
COMMENT ON COLUMN galaxy.held_message.message IS
	'The message with its schema and game version, without who sent it.';
CREATE INDEX held_message_system ON galaxy.held_message (system_address)
	WHERE system_address IS NOT NULL;
CREATE INDEX held_message_station ON galaxy.held_message (station_id) WHERE station_id IS NOT NULL;
CREATE INDEX held_message_name ON galaxy.held_message (system_name) WHERE system_name IS NOT NULL;
CREATE INDEX held_message_ready ON galaxy.held_message (id) WHERE is_ready;
CREATE INDEX held_message_age ON galaxy.held_message (held_at);
