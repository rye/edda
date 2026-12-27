// Searches that go on in the background, for administrators. The server keeps them, so they are here again after a visit.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import { FeedHttpError, forCommander, parseExact, ReaderRefused, readJson, type Credentials, type Numeric } from "./feeds";
import type { SearchRequest } from "./search-api";
import { decodeSearch, isActive, readDraft, type Draft } from "./search-fields";
import { modes, type Mode } from "./search-modes";
import { ly, Results, stoppedAt, type Answer } from "./search-results";
import { Ago, Button, ErrorNotice, Loading, Meter, Panel } from "./ui";

const path = "/v1/dashboard/deep-searches";
/** Identities exceed 2^53. */
const identities = new Set(["address", "system_address", "market_id"]);

type Reason = "canceled" | "time_limit" | "no_progress" | "too_large" | "restarted" | "data_changed" | "not_allowed" | "gave_way" | "failed";
export interface DeepSearch {
	id: string;
	kind: string;
	commander: string | null;
	/** The search as the page's URL has it. */
	view: Readonly<Record<string, unknown>> | null;
	state: "queued" | "running" | "complete" | "stopped";
	reason: Reason | null;
	problem: { error?: string; detail?: string } | null;
	ahead_in_queue: number | null;
	created_at: string;
	finished_at: string | null;
	expires_at: string | null;
	/** The moment that all results are from. */
	data_at: string | null;
	worked_seconds: Numeric;
	most_seconds: Numeric;
	radius_ly: number;
	searched_radius_ly: number;
	rows: Numeric;
	can_resume: boolean;
}
interface List {
	status: "available" | "disabled";
	searches: DeepSearch[];
	limits?: { work_seconds: number; keep_days: number; resume_seconds: number };
}

/** Why a search has only a part of the results, and what helps. */
const reasons: Record<Reason, string> = {
	canceled: "You stopped it.",
	time_limit: "The search reached its time limit. Try a smaller radius or narrower filters.",
	no_progress: "The next part of the area takes too long. Try a smaller radius or narrower filters.",
	too_large: "There is no room for more results. Ask for fewer, or delete an earlier search.",
	restarted: "The server restarted. Run it again.",
	data_changed: "The database has changed since this search stopped. Run again to search the latest data.",
	not_allowed: "Your account was not allowed to search in the background at that time.",
	gave_way: "The database needed the tables for something else.",
	failed: "Something went wrong.",
};

/** What the server refuses, in words. */
const refusals: Readonly<Record<string, string>> = {
	deep_search_queue_full: "Too many background searches are waiting. Try again when one has finished.",
	deep_search_storage_full: "There is no room for another background search. Delete one first.",
	deep_search_cannot_resume: "This search can no longer resume. Run it again.",
	deep_search_not_found: "This search is not there anymore.",
	deep_search_unsupported: "This search can't go on in the background.",
	admin_required: "Only administrators can search in the background.",
};

/** Reasons in a partial answer that hold in the background too. */
const never = new Set(["relative_time", "private_evidence", "unsupported_search"]);

const isActiveSearch = ({ state }: DeepSearch) => state === "queued" || state === "running";

async function change(target: string, method: "POST" | "DELETE", { token }: Credentials, body?: object): Promise<DeepSearch | undefined> {
	const response = await fetch(target, {
		method, mode: "same-origin", credentials: "same-origin", cache: "no-store", redirect: "error",
		// The page's no-referrer policy would send `Origin: null`, which the API refuses.
		referrerPolicy: "same-origin",
		headers: { ...(body && { "content-type": "application/json" }), ...(token && { authorization: `Bearer ${token}` }) },
		body: body && JSON.stringify(body),
	});
	if (response.ok) return response.status === 204 ? undefined : parseExact(await response.text(), identities);
	const problem = await response.json().catch(() => undefined) as { error?: string } | undefined;
	if (response.status === 401) throw new ReaderRefused();
	throw new FeedHttpError(response.status, problem?.error);
}

const words = (error: unknown) => error instanceof FeedHttpError && refusals[error.code ?? ""] ||
	(error instanceof FeedHttpError && error.status === 429 ? "The server is busy. Try again in a few seconds." : "The server did not answer. Try again in a minute.");

export interface DeepSearches {
	list?: List;
	/** Something is on its way to the server. */
	busy: boolean;
	problem?: string;
	/** What just happened, for the live region. */
	said?: string;
	/** Has the server search on. */
	submit: (request: SearchRequest, view: object) => void;
	act: (search: DeepSearch, action: "stop" | "resume" | "rerun" | "delete") => void;
}

/** The background searches of this account, or nothing if the server has none or they are not for this person. */
export function useDeepSearches(credentials: Credentials): DeepSearches | undefined {
	const client = useQueryClient();
	const { token, revision, commander, canMaintain, onRefused } = credentials;
	const queryKey = ["deep-searches", revision];
	const query = useQuery({
		queryKey, enabled: canMaintain === true, retry: false, networkMode: "always",
		queryFn: ({ signal }) => readJson<List>(path, signal, token),
		refetchInterval: ({ state }) => state.data?.searches.some(isActiveSearch) ? 2000 : false,
	});
	const [state, setState] = useState<{ busy: boolean; problem?: string; said?: string }>({ busy: false });
	const running = useRef(false);
	const send = async (said: string, work: () => Promise<unknown>) => {
		// A second click waits for the first one.
		if (running.current) return;
		running.current = true;
		setState({ busy: true });
		try {
			await work();
			setState({ busy: false, said });
		} catch (error) {
			setState({ busy: false, problem: words(error) });
			if (error instanceof ReaderRefused) onRefused?.();
		} finally {
			running.current = false;
			void client.invalidateQueries({ queryKey: ["deep-searches"] });
		}
	};
	if (canMaintain !== true || query.data?.status !== "available") return undefined;
	return {
		list: query.data, ...state,
		submit: (request, view) => void send("The search goes on in the background. You can leave this page.", () =>
			change(forCommander(path, commander), "POST", credentials, { kind: request.path.split("/").pop(), request: request.body ?? {}, view })),
		act: (search, action) => void send({ stop: "Stopped.", resume: "Resuming your search.", rerun: "Searching again with current data.", delete: "Deleted." }[action], () =>
			action === "delete" ? change(`${path}/${search.id}`, "DELETE", credentials) : change(`${path}/${search.id}/${action}`, "POST", credentials)),
	};
}

/** Whether a search that ran out of time could find more in the background. */
const canGoOn = (answer: Answer) => stoppedAt(answer) !== undefined && !never.has(answer.continuation?.unavailable ?? "") && answer.continuation !== undefined;

/** The button below a partial answer. */
export function DeepOffer({ answer, deep, start }: { answer: Answer; deep?: DeepSearches; start: () => void }) {
	if (!deep || !canGoOn(answer)) return null;
	const minutes = Math.round((deep.list?.limits?.work_seconds ?? 600) / 60);
	return <div className="search-recovery">
		<Button icon="clock" disabled={deep.busy} onClick={start}>Search in the background</Button>
		<p>Start a new search from the center with up to {minutes} {minutes === 1 ? "minute" : "minutes"} to finish. You can leave this page.</p>
	</div>;
}

/** What was searched for, as the form calls it. */
function title(mode: Mode, draft: Draft) {
	const { values } = readDraft(mode, draft);
	const parts = mode.fields.filter(field => field.key !== "radius_ly" && isActive(field, draft) && draft[field.key] !== field.initial).map(field => {
		const value = values[field.key];
		if (field.kind === "toggle") return value ? field.label : `${field.label}: no`;
		if (field.kind === "choice") return field.options.find(([option]) => option === value)?.[1];
		return field.kind === "text" ? value : `${field.label}: ${Array.isArray(value) ? value.join(", ") : typeof value === "number" ? value.toLocaleString("en-US") : value}`;
	});
	return [mode.label, ...parts.filter(part => typeof part === "string")].join(" · ");
}

function Status({ search }: { search: DeepSearch }): ReactNode {
	const { state, reason, problem, searched_radius_ly: searched, radius_ly: radius, ahead_in_queue: ahead } = search;
	const count = Number(search.rows);
	const found = `${count.toLocaleString("en-US")} ${count === 1 ? "result" : "results"}`;
	if (state === "queued") return <p>{ahead ? `Waiting. ${ahead === 1 ? "One search is" : `${ahead} searches are`} before it.` : "Starting soon."}</p>;
	if (state === "running") return <Meter label="Radius searched" value={searched} max={radius} text={`${Math.floor(searched).toLocaleString("en-US")} of ${ly(radius)}`} />;
	// The nearest are known before the whole radius is searched.
	if (state === "complete") return <p><strong>Complete.</strong> {found}{searched < radius ? ". Nothing nearer is missing." : ` in the whole ${ly(radius)}.`}</p>;
	return <p><strong>{searched > 0 ? `Searched only ${Math.floor(searched).toLocaleString("en-US")} of ${ly(radius)}.` : "Stopped before any part was finished."}</strong>{" "}
		{reasons[reason ?? "failed"]}{problem?.detail && ` ${problem.detail}.`}{searched > 0 && ` ${found} so far. There may be better ones farther out.`}</p>;
}

function Found({ search, credentials }: { search: DeepSearch; credentials: Credentials }) {
	const { data, error, refetch } = useQuery({
		// The results change with the radius, and a finished search never changes again.
		queryKey: ["deep-searches", credentials.revision, search.id, search.searched_radius_ly, search.data_at], staleTime: Infinity, retry: false, networkMode: "always",
		queryFn: ({ signal }) => readJson<{ answer: Answer | null }>(`${path}/${search.id}`, signal, credentials.token, identities),
	});
	if (error) return <ErrorNotice retry={() => void refetch()}>{words(error)}</ErrorNotice>;
	if (!data) return <Loading label="Loading results" />;
	const { mode, draft } = decodeSearch(modes, search.view ?? {});
	const { values } = readDraft(mode, draft);
	const rows = data.answer ? mode.rows(data.answer, values) : [];
	return <>
		{rows.length ? <div className="search-results"><Results mode={mode} values={values} rows={rows} name={`${search.id}:${search.searched_radius_ly}`} /></div> : <p>No matches in the area that was searched.</p>}
		{search.data_at && <p className="search-note">Results use a snapshot from <Ago time={search.data_at} />. Run again to include newer reports.</p>}
	</>;
}

/** One search. `focus` gets the focus if the search goes away. */
function Item({ search, deep, credentials, focus }: { search: DeepSearch; deep: DeepSearches; credentials: Credentials; focus: () => void }) {
	const [open, setOpen] = useState(false);
	const name = useId();
	const { mode, draft } = decodeSearch(modes, search.view ?? {});
	const active = isActiveSearch(search);
	const button = (label: string, action: Parameters<DeepSearches["act"]>[1]) =>
		<Button look="quiet" disabled={deep.busy} aria-describedby={name} onClick={() => { if (action === "delete") focus(); deep.act(search, action); }}>{label}</Button>;
	return <li>
		<h3 id={name}>{title(mode, draft)}</h3>
		<p className="search-note">Within {ly(search.radius_ly)}, started <Ago time={search.created_at} />.{search.expires_at && <> Kept until {new Date(search.expires_at).toLocaleDateString("en", { month: "long", day: "numeric" })}.</>}</p>
		<Status search={search} />
		{search.can_resume && <p className="search-note">Resume from the last completed radius if the database is unchanged. Run again starts from the center with current data.</p>}
		<div className="search-recovery">
			{Number(search.rows) > 0 && <Button aria-expanded={open} aria-describedby={name} onClick={() => setOpen(!open)}>{open ? "Hide results" : "Show results"}</Button>}
			{active && button("Stop", "stop")}
			{search.can_resume && button("Resume", "resume")}
			{!active && button("Run again", "rerun")}
			{!active && button("Delete", "delete")}
		</div>
		{open && <Found search={search} credentials={credentials} />}
	</li>;
}

/** The background searches, below the results. */
export function DeepSearchList({ deep, credentials }: { deep?: DeepSearches; credentials: Credentials }) {
	const list = useRef<HTMLDivElement>(null);
	const count = deep?.list?.searches.length ?? 0;
	const said = deep?.problem ?? deep?.said;
	const seen = useRef(count);
	useEffect(() => {
		// A search that was just added is at the top of the list, which can be out of view.
		if (count > seen.current) list.current?.scrollIntoView?.({ block: "nearest" });
		seen.current = count;
	}, [count]);
	if (!deep || !count && !said) return null;
	return <div ref={list} tabIndex={-1} className="search-deep"><Panel title="Background searches" note={`Only you can see them. The server keeps them for ${deep.list?.limits?.keep_days ?? 7} days after they end.`}>
		<div role="status">{said && <p className={deep.problem ? "search-stopped" : undefined}>{said}</p>}</div>
		<ul>{deep.list?.searches.map(search => <Item key={search.id} search={search} deep={deep} credentials={credentials} focus={() => list.current?.focus({ preventScroll: true })} />)}</ul>
	</Panel></div>;
}
