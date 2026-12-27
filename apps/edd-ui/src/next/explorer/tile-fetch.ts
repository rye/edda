// The browser's side of the tile feed. Both the explorer and the density map use it.
import { FeedHttpError, ReaderRefused } from "../feeds";
import type { TileFetch } from "./tile-cache";

export const explorerFeedPath = "/v1/dashboard/galaxy/explorer?formats=1,2,3";

export function tileFetcher(token: string | undefined, onRefused: () => void): TileFetch {
	return async (path, signal) => {
		// Tiles are immutable within a generation, so the browser cache may keep them.
		const response = await fetch(path, {
			signal, credentials: "same-origin", redirect: "error",
			headers: token ? { authorization: `Bearer ${token}` } : undefined,
		});
		if (response.status === 404) return "absent";
		if (response.status === 401 || response.status === 403) {
			onRefused();
			throw new ReaderRefused();
		}
		if (!response.ok) throw new FeedHttpError(response.status);
		return response.arrayBuffer();
	};
}
