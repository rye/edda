import type { Config } from "./config";
import { authorizes, readerToken, tokenDigest } from "./http";

/** A dashboard request that asks for access. */
export interface Action {
	method: string;
	path: string;
	/** Whether Bun answers it. The Rust API checks the routes proxied to it again. */
	native: boolean;
}

/**
 * Decides which dashboard requests may proceed. Every dashboard route asks here,
 * so finer permissions belong in an implementation of this interface.
 * Cross-site requests are refused before this, whatever the policy.
 */
export interface Access {
	allows(headers: Headers, action: Action): boolean;
	/** The Authorization value that a proxied dashboard request carries upstream. */
	upstream(headers: Headers): Promise<string | null>;
}

/** Allows everything. The server, not the browser, identifies itself to the API. */
function open(tokenFile?: string): Access {
	return {
		allows: () => true,
		// Read for each request, so a replaced token needs no restart. An API that trusts its devices needs none.
		upstream: async () => {
			const token = await readerToken(tokenFile).catch(() => undefined);
			return token === undefined ? null : `Bearer ${token}`;
		},
	};
}

/** Requires the reader token with every request. */
async function byToken(tokenFile?: string): Promise<Access> {
	const reader = await tokenDigest(tokenFile);
	return {
		allows: (headers, { native }) => native ? authorizes(headers, reader) : headers.has("authorization"),
		upstream: async headers => headers.get("authorization"),
	};
}

export const dashboardAccess = async (config: Pick<Config, "trustedDevices" | "readerTokenFile">): Promise<Access> =>
	config.trustedDevices ? open(config.readerTokenFile) : byToken(config.readerTokenFile);
