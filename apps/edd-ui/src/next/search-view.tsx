// The Search page. The URL holds the submitted search; the form holds edits to it until the next submit.
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { useCallback, useContext, useEffect, useId, useRef, useState, type FormEvent } from "react";
import { sessionContext } from "./access";
import { usePageLocation } from "./page-location";
import { whenBusy } from "./private-reads";
import { runSearch, SearchFailure } from "./search-api";
import { ContinuationControls, ContinuationStatus, useContinuation } from "./search-continue";
import { DeepOffer, DeepSearchList, useDeepSearches } from "./search-deep";
import { carryDraft, decodeSearch, emptyDraft, encodeSearch, readDraft, type Draft } from "./search-fields";
import { CenterControl, focusProblem, ModeTabs, SearchForm, useCenter, type Problems } from "./search-form";
import { modes, type Mode } from "./search-modes";
import { movedSearch } from "./search-moved";
import { Limitations, QueryStatus, Recovery, Results, type Answer } from "./search-results";
import type { Preset } from "./search-presets";
import { started } from "./stances/fill";
import { useStances } from "./stances/state";
import type { DirectorySystem } from "./system-directory";
import { Button, Empty, Hero, Icon, Loading, Panel } from "./ui";

const without = (problems: Problems, keys: readonly string[]): Problems =>
	Object.fromEntries(Object.entries(problems).filter(([key]) => !keys.includes(key)));

/** Whether two drafts ask for different things. Hidden fields and spelled-out defaults do not count. */
function differs(mode: Mode, a: Draft, b: Draft) {
	const asked = (draft: Draft) => JSON.stringify([encodeSearch(mode, draft), readDraft(mode, draft).problems]);
	return asked(a) !== asked(b);
}

export function SearchView() {
	const router = useRouter();
	const client = useQueryClient();
	const session = useContext(sessionContext);
	const { token, commander, revision, onRefused } = session;
	const { search: url, left } = movedSearch(modes, usePageLocation().search as Readonly<Record<string, unknown>>);
	const address = JSON.stringify(url);
	const { mode, draft: submitted, invalid } = decodeSearch(modes, url);

	/** What the form has once somebody changed it. */
	const [draft, setDraft] = useState<Draft>();
	const [problems, setProblems] = useState<Problems>(invalid);
	const [shown, setShown] = useState(address);
	const [picked, setPicked] = useState<ReadonlyMap<string, DirectorySystem>>(new Map());
	const current = shown === address;
	if (!current) {
		setShown(address);
		setDraft(undefined);
		setProblems(invalid);
	}
	const stances = useStances();
	const form = (current ? draft : undefined) ?? started(mode.fields, submitted, stances);

	const { values, problems: unread, missing } = readDraft(mode, submitted);
	const usable = !missing && Object.keys(invalid).length === 0 && Object.keys(unread).length === 0;
	const center = useCenter(submitted.system, picked);
	const formCenter = useCenter(form.system, picked);
	const ready = usable && (!center || center.position !== undefined);
	const request = ready ? mode.request(values, center?.position) : undefined;
	const queryKey = ["search", revision, request];
	const query = useQuery({
		queryKey,
		enabled: request !== undefined,
		queryFn: ({ signal }) => runSearch({ ...request!, path: `${request!.path}?resumable=true` }, signal, { token, commander }),
		// A search runs when asked for. Back and forward show the earlier answer.
		staleTime: Infinity, gcTime: 300_000, ...whenBusy, networkMode: "always",
		refetchOnWindowFocus: false, refetchOnReconnect: false,
	});
	// A repeat of a refused search pauses while nobody sees the window.
	const searching = query.fetchStatus !== "idle";
	const asked = useRef(false);
	const status = useRef<HTMLDivElement>(null);
	const section = useRef<HTMLElement>(null);
	const toResults = useCallback(() => section.current?.focus({ preventScroll: true }), []);
	const continuation = useContinuation(queryKey, query.data as Answer | undefined, searching, session, toResults);
	const deep = useDeepSearches(session);
	const formId = useId();
	useEffect(() => {
		// On a phone the form fills the screen, so a search that was just asked for brings its results into view.
		if (!searching || !asked.current) return;
		asked.current = false;
		if (status.current && status.current.getBoundingClientRect().top > window.innerHeight * .7) status.current.scrollIntoView?.({ block: "start" });
	}, [searching]);
	const unauthorized = query.error instanceof SearchFailure && query.error.reason === "unauthorized";
	useEffect(() => {
		if (unauthorized) onRefused?.();
	}, [unauthorized, onRefused]);

	function edit(key: string, value: string) {
		setDraft({ ...form, [key]: value });
		// A name in one box is enough for the other.
		setProblems(without(problems, [key, "mode", ...mode.fields.filter(field => field.requiredWithout?.key === key).map(field => field.key)]));
	}
	function fill({ fields, alone, ask }: Pick<Preset, "fields" | "alone" | "ask">) {
		setProblems({ ...alone ? {} : without(problems, [...Object.keys(fields), "mode"]), ...ask && { [ask.key]: ask.problem } });
		setDraft({ ...alone ? { ...emptyDraft(mode), system: form.system, radius_ly: form.radius_ly || "200" } : form, ...fields });
	}
	function pick(row?: DirectorySystem) {
		if (row) setPicked(previous => new Map(previous).set(row.address, row));
		edit("system", row?.address ?? "");
	}
	function submit(event: FormEvent<HTMLFormElement>) {
		event.preventDefault();
		const { values: next, problems } = readDraft(mode, form);
		const found: Record<string, string> = { ...problems };
		const element = event.currentTarget;
		const box = element.querySelector<HTMLInputElement>(".search-center [role=combobox]");
		if (box?.value.trim()) found.system = "Choose a system from the list, or clear the box.";
		setProblems(found);
		if (focusProblem(element, mode, found)) return;
		if (found.system) {
			box?.focus();
			return;
		}
		asked.current = true;
		// "Search again" goes away with the search that it starts, and would take the focus with it.
		const { submitter } = event.nativeEvent as SubmitEvent;
		if (submitter && !element.contains(submitter)) toResults();
		const search = encodeSearch(mode, form);
		if (request && JSON.stringify(search) === JSON.stringify(encodeSearch(mode, submitted))) void query.refetch();
		else {
			// Submitting always searches, even where an earlier answer is still cached.
			client.removeQueries({ queryKey: ["search", revision, mode.request(next, formCenter?.position)], exact: true });
			void router.navigate({ to: "/search", search, resetScroll: false });
		}
	}

	function retry() {
		toResults();
		if (!searching) void query.refetch();
	}

	const pageOf = (item: Mode) => item === mode ? url : encodeSearch(item, carryDraft(mode, item, form));
	// A failed refresh keeps the earlier results.
	const answered = request !== undefined && query.data !== undefined;
	const rows = answered ? mode.rows(query.data, values) : [];
	const outdated = answered && differs(mode, form, submitted);
	const name = JSON.stringify(request);
	return <>
		<Hero size="small" title="Search" lede={mode.about} tabs={<ModeTabs modes={modes} mode={mode}
			href={item => router.buildLocation({ to: "/search", search: pageOf(item) }).href}
			open={item => void router.navigate({ to: "/search", search: pageOf(item), resetScroll: false })} />} />
		<SearchForm id={formId} mode={mode} draft={form} problems={problems} edit={edit} fill={fill} submit={submit}
			place={<CenterControl address={form.system} center={formCenter} problem={problems.system ?? formCenter?.problem} pick={pick} />} />
		<section ref={section} tabIndex={-1} className="search-found" aria-label="Results" aria-busy={searching || undefined}>
			{/* One live region that outlives each search, so every change of state is announced. */}
			<div ref={status} className="search-status" role="status">
				{left && <p className="search-note">This search has moved here from Systems, and now ranks what it finds.{left.length > 0 && ` Left out: ${left.join("; ")}.`}</p>}
				{request ? <QueryStatus mode={mode} values={values} center={center} query={query} /> :
					usable && center && <p>{center.pending ? "Looking up the center system…" : center.problem}{" "}
						{center.retry && <Button icon="refresh-cw" onClick={center.retry}>Try again</Button>}</p>}
				{answered && !searching && <ContinuationStatus answer={query.data as Answer} at={continuation.at} />}
				{outdated && <div className="search-outdated"><Icon name="warning" /><p>The form has changed. These results are for the previous search.</p>
					<Button type="submit" form={formId}>Search again</Button></div>}
			</div>
			{answered && !searching && <ContinuationControls answer={query.data as Answer} continuation={continuation} restart={retry} />}
			{answered && !searching && <DeepOffer answer={query.data as Answer} deep={deep} start={() => deep?.submit(request, encodeSearch(mode, submitted))} />}
			{answered && <Recovery mode={mode} values={values} answer={query.data as Answer} form={form} submitted={submitted} fill={fields => fill({ fields })} retry={query.error ? undefined : retry} />}
			{request && searching && !answered && <Panel><Loading label="Searching" lines={9} /></Panel>}
			{rows.length > 0 && <div className="search-results" data-outdated={outdated || undefined}><Results key={name} mode={mode} values={values} rows={rows} name={name} /></div>}
			{answered && mode.extra?.(query.data)}
			{!request && missing && <Empty icon={mode.icon} title={mode.question ?? `Which ${mode.label.toLowerCase().replace(/ies$/, "y")} are you after?`}>{mode.presets ? "Type its name above, or choose a quick pick." : "Fill in the form above."}</Empty>}
		</section>
		<DeepSearchList deep={deep} credentials={session} />
		<div className="search-coverage">
			<p>Based on what players have reported. Prices, services and people may have changed since.</p>
			{answered && <Limitations answer={query.data as Answer} />}
		</div>
	</>;
}
