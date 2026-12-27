// The browser's side of the tile feed. Both the explorer and the density map use it.
import { FeedHttpError, readJson, ReaderRefused } from "../feeds";
import type { TileFetch } from "./tile-cache";
import { parseExplorerFeed, type ExplorerFeed, type TileFormat } from "./tile-format";

export const explorerFeedPath = "/v1/dashboard/galaxy/explorer";
/** What to ask for, best first. A server refuses the formats that are newer than it is. */
const formatRequests: readonly (readonly TileFormat[])[] = [[1, 2, 3], [1, 2], [1]];

/**
 * Reads which tiles there are. During an update, an older server can answer: then this asks for the formats
 * that it knows. A map that already shows a newer format (`held`) fails instead, and so keeps its tiles.
 */
export async function readExplorerFeed(signal: AbortSignal, token?: string, held?: TileFormat): Promise<ExplorerFeed> {
	for (const [i, formats] of formatRequests.entries()) {
		try {
			return parseExplorerFeed(await readJson<unknown>(`${explorerFeedPath}?formats=${formats.join(",")}`, signal, token));
		} catch (error) {
			const next = formatRequests[i + 1];
			if (!next || !(error instanceof FeedHttpError) || error.code !== "invalid_formats" || held && !next.includes(held)) throw error;
		}
	}
	throw new Error("There is always one more request or an error.");
}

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
