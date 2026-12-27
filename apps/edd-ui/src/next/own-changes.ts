// Changes to what belongs to the account that is signed in.
import { FeedHttpError, ReaderRefused } from "./feeds";

/** Fails with a `FeedHttpError` that has the whole answer. `leaving` lets a small one finish after the page is closed. */
export async function sendChange<T>(method: string, path: string, change: object, leaving = false): Promise<T> {
	const body = JSON.stringify(change);
	const response = await fetch(path, {
		method, mode: "same-origin", credentials: "same-origin", cache: "no-store", redirect: "error",
		// The page's no-referrer policy would send `Origin: null`, which the API refuses.
		referrerPolicy: "same-origin",
		// Browsers refuse more than 64 KiB of these at once, and a letter has at most 3 bytes.
		keepalive: leaving && body.length < 20_000,
		headers: { "content-type": "application/json" }, body,
	});
	if (response.ok) return await response.json() as T;
	const problem = await response.json().catch(() => undefined) as { error?: string } | undefined;
	if (response.status === 401) throw new ReaderRefused();
	throw new FeedHttpError(response.status, problem?.error, problem);
}
