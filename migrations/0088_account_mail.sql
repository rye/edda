-- Owner: edd-accounts. Links sent by email, and a history of changes to accounts.
ALTER TABLE edd_account.link
	-- The address that the link was sent to. NULL if an operator passed it on.
	ADD COLUMN email TEXT CHECK (length(email) <= 254 AND email ~ '^[^[:space:][:cntrl:]@]+@[^[:space:][:cntrl:]@]+$'),
	DROP CONSTRAINT link_purpose_check,
	ADD CONSTRAINT link_purpose_check CHECK (purpose IN ('enroll', 'invite', 'recover', 'change_email')),
	ADD CONSTRAINT link_email_check1 CHECK (email IS NOT NULL OR purpose = 'enroll');

CREATE TABLE edd_account.event (
	id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
	at TIMESTAMPTZ NOT NULL DEFAULT now(),
	account_id UUID NOT NULL REFERENCES edd_account.account ON DELETE CASCADE,
	-- NULL for an operator with access to the database.
	actor_id UUID REFERENCES edd_account.account ON DELETE SET NULL,
	kind TEXT NOT NULL CHECK (kind ~ '^[a-z_]{1,32}$'),
	-- An address or the name of a passkey. Never a token.
	detail TEXT CHECK (length(detail) <= 254)
);
CREATE INDEX event_account ON edd_account.event (account_id, id);
CREATE INDEX event_actor ON edd_account.event (actor_id);
