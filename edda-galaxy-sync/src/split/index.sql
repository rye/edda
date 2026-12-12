PRAGMA journal_mode = DELETE;
PRAGMA synchronous = EXTRA;
PRAGMA foreign_keys = ON;
CREATE TABLE IF NOT EXISTS source (
	singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
	binding TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS resume (
	singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
	state BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS shards (
	shard INTEGER PRIMARY KEY,
	system_count INTEGER NOT NULL,
	min_id64 BLOB,
	max_id64 BLOB,
	min_date TEXT,
	max_date TEXT,
	manifest_entry TEXT NOT NULL
);
-- Eight-byte big-endian addresses preserve the entire unsigned domain and
-- sort numerically. Duplicate identities are retained at their source ordinals.
CREATE TABLE IF NOT EXISTS systems (
	id64 BLOB NOT NULL CHECK (length(id64) = 8),
	ordinal INTEGER NOT NULL,
	shard INTEGER NOT NULL REFERENCES shards(shard) DEFERRABLE INITIALLY DEFERRED,
	stamped_at TEXT,
	PRIMARY KEY (shard, ordinal)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS systems_by_id64 ON systems (id64);
