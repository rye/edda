// Going on with a search that ran out of time. The server keeps what it had, and gives a token that works once.
import { useQueryClient, type QueryKey } from "@tanstack/react-query";
import { useCallback, useEffect, useRef, useState } from "react";
import type { Credentials } from "./feeds";
import { failures, runSearch, SearchFailure } from "./search-api";
import { ly, stoppedAt, type Answer } from "./search-results";
import { Button } from "./ui";

/** Why the server keeps nothing of a search. A reason that is not here gets no more than the general words. */
const reasons: Record<string, string> = {
	relative_time: "It has a filter, such as an age or missing footfall, that depends on the time of the search.",
	private_evidence: "It depends on your journal, which can change in between.",
	unsupported_search: "This kind of search, or one of its filters, has no safe place to go on from.",
	data_changed: "New galaxy data came in while it ran, so its parts might not fit together.",
	no_progress: "The next part of the area takes longer than one request may.",
	work_limit: "It has had all the time that one search may take.",
	not_verified: "The server could not make sure that the data stayed the same.",
	expired: "It was started too long ago.",
	busy: "Too many unfinished searches are kept right now.",
	too_large: "What it found so far is too much to keep.",
};

/** The token to go on with, if the server gave one. */
const offered = (answer?: Answer) => answer?.search_complete === false && typeof answer.continuation?.token === "string" ? answer.continuation.token : undefined;

/** How going on from one answer went. */
type Progress = { from: Answer; at: "running" | "stopped" | SearchFailure };

export interface Continuation {
	at?: Progress["at"];
	start: () => void;
	stop: () => void;
}

/**
 * Goes on with the answer to a query, and puts the longer answer in its place. Until then, and if it fails, the answer
 * stays. A new search, another commander or leaving the page calls it off.
 */
export function useContinuation(queryKey: QueryKey, answer: Answer | undefined, searching: boolean, { token: reader, commander, onRefused }: Credentials, /** Takes the focus when the button goes away. */ focus: () => void): Continuation {
	const client = useQueryClient();
	const [progress, setProgress] = useState<Progress>();
	const running = useRef<AbortController>(undefined);
	const name = JSON.stringify(queryKey);
	// Also when an answer is replaced, which ends the request that brought it.
	useEffect(() => () => {
		running.current?.abort();
		running.current = undefined;
		setProgress(undefined);
	}, [name, answer, searching, reader, commander]);
	const start = useCallback(async () => {
		const token = offered(answer);
		// A second click must not use the token again.
		if (!answer || !token || searching || running.current) return;
		const request = new AbortController();
		running.current = request;
		setProgress({ from: answer, at: "running" });
		try {
			const next = await runSearch({ path: "/v1/dashboard/search/galaxy/continue", body: { token } }, request.signal, { token: reader, commander });
			if (request.signal.aborted) return;
			if (!offered(next as Answer) && document.activeElement?.closest(".search-continue")) focus();
			client.setQueryData(JSON.parse(name) as QueryKey, next);
		} catch (error) {
			if (request.signal.aborted) return;
			const failure = error instanceof SearchFailure ? error : new SearchFailure("unavailable");
			setProgress({ from: answer, at: failure });
			if (failure.reason === "unauthorized") onRefused?.();
		} finally {
			if (running.current === request) running.current = undefined;
		}
	}, [client, name, answer, searching, reader, commander, onRefused, focus]);
	const stop = useCallback(() => {
		if (!answer || !running.current) return;
		running.current.abort();
		running.current = undefined;
		setProgress({ from: answer, at: "stopped" });
	}, [answer]);
	return { at: progress?.from === answer ? progress?.at : undefined, start, stop };
}

/** What happens now, for the live region. */
export function ContinuationStatus({ answer, at }: { answer: Answer; at: Continuation["at"] }) {
	const radius = stoppedAt(answer)?.radius;
	if (!at || !radius) return null;
	if (at === "running") return <p>Searching farther out than {ly(radius)}…</p>;
	if (at === "stopped") return <p>Stopped. The results within {ly(radius)} are still here.</p>;
	const { title, next } = failures[at.reason];
	return <p><strong>{title}</strong> {next} The results within {ly(radius)} are still here.</p>;
}

/** The buttons, or why there are none. Put it outside of the live region. */
export function ContinuationControls({ answer, continuation: { at, start, stop }, restart }: {
	answer: Answer; continuation: Continuation;
	/** Searches again from the center. */
	restart: () => void;
}) {
	const token = offered(answer);
	const reason = answer.continuation?.unavailable;
	// Without a covered part there is nothing to go on from, and the page says so already.
	if (!stoppedAt(answer)?.radius || !token && !reason) return null;
	if (!token) return <div className="search-recovery"><p>This search can't go on from here. {reasons[reason!]} To cover the rest, start again with a smaller radius or stricter limits.</p></div>;
	const isOver = at instanceof SearchFailure && !failures[at.reason].retry;
	return <div className="search-recovery search-continue">
		{/* One button that changes, so that the focus stays on it. */}
		{isOver ? <Button icon="refresh-cw" onClick={restart}>Start this search again</Button> :
			<Button icon={at === "running" ? "x" : "search"} onClick={at === "running" ? stop : start}>{at === "running" ? "Stop" : "Continue searching"}</Button>}
	</div>;
}
