// How pages ask an API that has room for only a few reads at a time.
import { FeedHttpError } from "./feeds";
import { SearchFailure } from "./search-api";

/** How long to wait before the first repeat, in milliseconds. Each later wait is twice as long. */
export const patience = { wait: 300 };
const most = 3;

/** The API had no room for the read. It says so at once and does not queue it. */
export const isBusy = (error: unknown) => error instanceof FeedHttpError ? error.status === 429 || error.status === 503 : error instanceof SearchFailure && error.reason === "busy";

/** Options of a query that asks again a few times while the API is busy, before it says that it failed. */
export const whenBusy = {
	retry: (failures: number, error: Error) => failures < most && isBusy(error),
	retryDelay: (failures: number) => patience.wait * 2 ** failures,
};

const longest = 15_000;
let last: Promise<unknown> = Promise.resolve();
/**
 * Reads what belongs to the commander, one at a time. The API has two places for such reads,
 * which every window shares. One that is to be repeated goes to the end of the line.
 */
export function inTurn<T>(signal: AbortSignal, read: (signal: AbortSignal) => Promise<T>): Promise<T> {
	const next = last.then(() => {
		signal.throwIfAborted();
		// One that never ends must not hold up the others.
		return read(AbortSignal.any([signal, AbortSignal.timeout(longest)]));
	});
	last = next.catch(() => {});
	return next;
}
