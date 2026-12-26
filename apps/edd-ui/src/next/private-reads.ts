// How pages ask an API that has room for only a few reads at a time.
import { FeedHttpError } from "./feeds";
import { SearchFailure } from "./search-api";

/** How long to wait before the first repeat, in milliseconds. Each later wait is about twice as long. */
export const patience = { wait: 300 };
const most = 3;
/** The API has two places for reads of the commander's data with a database, and four without. Every window shares them. */
const places = 2;

/** The API is still building what it answers from. That takes longer than a few repeats. */
export const isWaiting = (error: unknown) => error instanceof FeedHttpError && Boolean(error.code?.startsWith("journal_index_"));

/** The API had no room for the read. It says so at once and does not queue it. */
export const isBusy = (error: unknown) => error instanceof FeedHttpError ? (error.status === 429 || error.status === 503) && !isWaiting(error)
	: error instanceof SearchFailure && error.reason === "busy";

/** Options of a query that asks again a few times while the API is busy, before it says that it failed. */
export const whenBusy = {
	retry: (failures: number, error: Error) => failures < most && isBusy(error),
	// Others were refused as well, so they must not all come back at the same moment.
	retryDelay: (failures: number) => patience.wait * 2 ** failures * (.5 + Math.random()),
};

/** What goes first: a part of the page that shows nothing yet, then more of its rows, then newer values for the others. */
export const urgency = { missing: 0, more: 1, refresh: 2 } as const;
interface Turn { urgency: number; start: () => void }

const longest = 15_000;
let running = 0;
let line: Turn[] = [];
let watched: Document | undefined;

/** Starts what has a place. A page that nobody sees asks for nothing, and goes on when someone looks. */
function next() {
	const page = globalThis.document as Document | undefined;
	if (line.length && page?.hidden) {
		if (watched !== page) page.addEventListener("visibilitychange", next);
		watched = page;
		return;
	}
	while (running < places && line.length) {
		const first = line.reduce((first, turn) => turn.urgency < first.urgency ? turn : first);
		line = line.filter(turn => turn !== first);
		running++;
		first.start();
	}
}

/**
 * Reads what belongs to the commander, two at a time over all parts of the page. A read that is called off leaves the
 * line, and one that is to be repeated goes to its end.
 */
export async function inTurn<T>(signal: AbortSignal, read: (signal: AbortSignal) => Promise<T>, urgent: number = urgency.missing): Promise<T> {
	signal.throwIfAborted();
	await new Promise<void>((resolve, reject) => {
		const leave = () => { line = line.filter(other => other !== turn); reject(signal.reason); };
		const turn = { urgency: urgent, start: () => { signal.removeEventListener("abort", leave); resolve(); } };
		signal.addEventListener("abort", leave, { once: true });
		line.push(turn);
		next();
	});
	try {
		// One that never ends must not hold up the others.
		return await read(AbortSignal.any([signal, AbortSignal.timeout(longest)]));
	} finally {
		running--;
		next();
	}
}

/** `inTurn` with the repeats of `whenBusy`, for a read that is not a query of its own, such as a page of a list. */
export async function inTurnWhenBusy<T>(signal: AbortSignal, read: (signal: AbortSignal) => Promise<T>, urgent?: number): Promise<T> {
	for (let failures = 0; ; failures++) {
		try {
			return await inTurn(signal, read, urgent);
		} catch (error) {
			if (signal.aborted || !whenBusy.retry(failures, error as Error)) throw error;
		}
		await new Promise<void>((resolve, reject) => {
			const stop = () => { clearTimeout(timer); reject(signal.reason); };
			const timer = setTimeout(() => { signal.removeEventListener("abort", stop); resolve(); }, whenBusy.retryDelay(failures));
			signal.addEventListener("abort", stop, { once: true });
		});
	}
}
