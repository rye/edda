-- Owner: edd-accounts. Links that take a signed-in user to a new sign-in domain.
ALTER TABLE edd_account.link
	DROP CONSTRAINT link_purpose_check,
	ADD CONSTRAINT link_purpose_check
		CHECK (purpose IN ('enroll', 'invite', 'recover', 'change_email', 'move')),
	DROP CONSTRAINT link_email_check1,
	ADD CONSTRAINT link_email_check1 CHECK (email IS NOT NULL OR purpose IN ('enroll', 'move'));
