-- Owner: edd-accounts. People who can sign in, their passkeys and their sessions.
-- Private keys never reach this database, and tokens are stored only as hashes.
CREATE SCHEMA edd_account;
REVOKE ALL ON SCHEMA edd_account FROM PUBLIC;

CREATE TABLE edd_account.migration (
	version INTEGER PRIMARY KEY,
	sha256 TEXT NOT NULL CHECK (sha256 ~ '^[0-9a-f]{64}$'),
	applied_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE edd_account.account (
	id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
	email TEXT NOT NULL CHECK (length(email) <= 254 AND email ~ '^[^[:space:][:cntrl:]@]+@[^[:space:][:cntrl:]@]+$'),
	-- NULL until the holder of the address has confirmed it.
	email_verified_at TIMESTAMPTZ,
	name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64 AND name !~ '[[:cntrl:]]'),
	is_admin BOOLEAN NOT NULL DEFAULT false,
	disabled_at TIMESTAMPTZ,
	created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX account_email ON edd_account.account (lower(email));

CREATE TABLE edd_account.passkey (
	id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	-- The relying party ID. Browsers offer a passkey only for this domain.
	domain TEXT NOT NULL CHECK (length(domain) BETWEEN 1 AND 253),
	credential_id BYTEA NOT NULL UNIQUE CHECK (length(credential_id) BETWEEN 1 AND 1023),
	name TEXT NOT NULL CHECK (length(name) BETWEEN 1 AND 64 AND name !~ '[[:cntrl:]]'),
	-- The public key, signature counter and backup flags.
	credential JSONB NOT NULL,
	created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	last_used_at TIMESTAMPTZ
);
CREATE INDEX passkey_account ON edd_account.passkey (account_id);

CREATE TABLE edd_account.session (
	id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
	token_hash BYTEA NOT NULL UNIQUE CHECK (length(token_hash) = 32),
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	-- Removing a passkey ends the sessions that it started.
	passkey_id UUID NOT NULL REFERENCES edd_account.passkey ON DELETE CASCADE,
	device TEXT NOT NULL CHECK (length(device) <= 200),
	created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	-- When a passkey was last checked, which sensitive changes require to be recent.
	verified_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	expires_at TIMESTAMPTZ NOT NULL
);
CREATE INDEX session_account ON edd_account.session (account_id);
CREATE INDEX session_passkey ON edd_account.session (passkey_id);

-- Single-use links. A new link replaces an unused one for the same purpose.
CREATE TABLE edd_account.link (
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	purpose TEXT NOT NULL CHECK (purpose IN ('enroll')),
	token_hash BYTEA NOT NULL UNIQUE CHECK (length(token_hash) = 32),
	created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
	expires_at TIMESTAMPTZ NOT NULL,
	PRIMARY KEY (account_id, purpose)
);
