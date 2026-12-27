// The Search page for those who are not signed in. Only the searches that the operator offers run, so the page
// lists them. It runs one only when somebody presses its button, and never changes a question by itself.
import { useMutation, useQuery } from "@tanstack/react-query";
import { useRouter } from "@tanstack/react-router";
import { useEffect, useId, useRef, useState, type FormEvent, type ReactNode } from "react";
import { usePageLocation } from "./page-location";
import { covers, listOffers, PublicFailure, searchPublic, type Offer, type PublicRequest } from "./public-search-api";
import { centers, changes, facts, guestModes as modes, kindMode, placeText, presented, publicRequest, type Change } from "./public-modes";
import type { Position } from "./search-columns";
import { carryDraft, decodeSearch, encodeSearch, readDraft, type Draft, type Values } from "./search-fields";
import { focusProblem, ModeTabs, SearchForm, type Problems } from "./search-form";
import type { Mode } from "./search-modes";
import { Limitations, QueryStatus, Results, type Answer } from "./search-results";
import { Button, Chip, Chips, Empty, Hero, Icon, Loading, Notice, Panel } from "./ui";

const sol: Position = [0, 0, 0];
const axes = ["x", "y", "z"] as const;
type Coordinates = readonly [x: string, y: string, z: string];

/** The place that three boxes hold, or undefined if one is no number. The API has the same limit. */
function readPlace(texts: Coordinates): Position | undefined {
	const place = texts.map(text => /^[-+]?(?:\d+(?:\.\d+)?|\.\d+)$/.test(text.trim()) ? Number(text) : NaN);
	return place.every(axis => Math.abs(axis) <= 100_000) ? place as unknown as Position : undefined;
}
function splitPlace(text: unknown): Coordinates | undefined {
	const parts = typeof text === "string" ? text.split(",") : [];
	return parts.length === 3 ? parts as unknown as Coordinates : undefined;
}

function PlaceControl({ place, name, problem, change }: { place: Coordinates; name?: string; problem?: string; change: (place: Coordinates) => void }) {
	const id = useId();
	const at = readPlace(place);
	return <div className="search-center search-coordinates" role="group" aria-labelledby={id} aria-describedby={`${id}-note`}>
		<span id={id}>Near</span>
		<p><Icon name="map-pin" /><strong>{name ?? (at ? placeText(at) : "Coordinates")}</strong></p>
		<div>{axes.map((axis, index) => <label key={axis}>{axis.toUpperCase()} <input name={axis} type="text" autoComplete="off" value={place[index]} aria-invalid={problem && !at ? true : undefined}
			onChange={event => change(place.with(index, event.target.value) as unknown as Coordinates)} /></label>)}</div>
		<small id={`${id}-note`} className={problem && "search-problem"}>{problem ?? "Light-years from Sol, as on the galaxy map."}</small>
	</div>;
}

/** A search that somebody asked for, as it was sent. */
interface Question {
	kind: string;
	request: PublicRequest;
	mode: Mode;
	values: Values;
	/** Whether it is one on offer, and not the one in the form. */
	isOffer?: boolean;
}
/** `page` is the address that it was asked at. */
type Sent = Question & { page: string };

const offered = (offer: Offer, center: Position): Question => {
	const request = { ...offer.request, center };
	return { kind: offer.kind, request, ...presented(offer.kind, request), isOffer: true };
};
const about = ({ mode, request }: Question) => `${mode.label} near ${placeText(request.center)}`;
const Facts = ({ request }: { request: PublicRequest }) => <ul className="search-facts">{facts(request).map(([label, value]) => <li key={label}>{label}: <strong>{value}</strong></li>)}</ul>;
const Changes = ({ changes }: { changes: readonly Change[] }) => <ul className="search-changes">{changes.map(({ label, from, to }) => <li key={label}>
	{label}: <strong>{to}</strong>{from === undefined ? " (you did not choose one)" : ` instead of ${from}`}</li>)}</ul>;

/** One search that would run. With `asked`, it says how it differs from that. */
function OfferItem({ offer, place, asked, run, busy }: { offer: Offer; place?: Position; asked?: Question; run: (question: Question) => void; busy: boolean }) {
	const id = useId();
	const isHere = place !== undefined && covers(offer, place);
	const question = offered(offer, isHere ? place : offer.request.center);
	const isOther = asked && (offer.kind !== asked.kind || !offer.differs);
	return <li>
		<div>
			<h3 id={id}><Icon name={question.mode.icon} />{about(question)}</h3>
			{asked && !isOther ? <Changes changes={changes(offer, asked.request, question.request.center)} /> : <>
				{isOther && <p>{offer.kind === "systems" ? "Finds systems. Choose one of them, then look around it with a second search." : "Looks for something else."}</p>}
				<Facts request={question.request} />
			</>}
			{offer.within_ly > 0 && <p className="search-note">Choose a center within {offer.within_ly.toLocaleString("en-US")} ly of {placeText(offer.request.center)}.</p>}
		</div>
		<Button icon="search" aria-describedby={id} aria-disabled={busy || undefined} onClick={() => run(question)}>{asked ? "Run this instead" : "Run this search"}</Button>
	</li>;
}

/** Turns true once the time has come. */
function useReached(at?: number) {
	const [now, setNow] = useState(Date.now);
	useEffect(() => {
		if (at === undefined) return;
		const timer = setTimeout(() => setNow(Date.now()), Math.max(0, at - Date.now()) + 10);
		return () => clearTimeout(timer);
	}, [at]);
	return at === undefined || now >= at;
}

/** Why a search did not run, and when it may. It is read out, so it holds no list and counts no seconds. */
function Refusal({ failure }: { failure: PublicFailure }) {
	const mayRetry = useReached(failure.retryAt);
	const { kind, title, next } = failure.text;
	const seconds = failure.seconds ?? 5;
	return <div className="search-failure" data-later={kind === "later" || undefined}><p><strong>{title}</strong> {next}{" "}
		{kind === "later" && (mayRetry ? "You can try the same search again now." : `You can try the same search again in ${seconds} ${seconds === 1 ? "second" : "seconds"}.`)}</p></div>;
}

function RetryButton({ failure, retry }: { failure: PublicFailure; retry: () => void }) {
	const mayRetry = useReached(failure.retryAt);
	return failure.retryAt !== undefined && <Button icon="refresh-cw" disabled={!mayRetry} onClick={retry}>Try again</Button>;
}

/** Other searches after a refusal. None of them runs before somebody chooses it. */
function Alternatives({ failure, asked, run, busy }: { failure: PublicFailure; asked: Question; run: (question: Question) => void; busy: boolean }) {
	const offers = failure.alternatives.filter(offer => kindMode(offer.kind));
	if (!offers.length) return null;
	return <Panel title={failure.text.kind === "later" ? "Lower-cost searches" : "Available alternatives"}
		note="Your original search stays in the form. Review what changes before choosing an alternative.">
		<ul className="search-offers">{offers.map((offer, index) => <OfferItem key={index} offer={offer} place={asked.request.center} asked={asked} run={run} busy={busy} />)}</ul>
		<p className="search-note">Sorting by distance can miss a better match farther away. Several smaller searches don’t prove what is best overall.</p>
	</Panel>;
}

/** Everything that runs now, what the open tab is about first. */
function OpenSearches({ offers, mode, place, run, busy }: { offers: readonly Offer[]; mode: Mode; place?: Position; run: (question: Question) => void; busy: boolean }) {
	const shown = offers.filter(offer => kindMode(offer.kind));
	const isHere = (offer: Offer) => place !== undefined && covers(offer, place);
	const own = shown.filter(offer => kindMode(offer.kind) === mode).sort((a, b) => Number(isHere(b)) - Number(isHere(a)));
	const others = shown.filter(offer => kindMode(offer.kind) !== mode);
	const list = (some: readonly Offer[]) => <ul className="search-offers">{some.map(offer => <OfferItem key={JSON.stringify(offer.request)} offer={offer} place={place} run={run} busy={busy} />)}</ul>;
	return <Panel title="Searches open to everyone" note="Choose a search below. You can move its center within the area shown.">
		{own.length > 0 ? list(own) : <p>{others.length > 0 ? `None of them is about ${mode.label.toLowerCase()} right now.` : "None is open right now. Sign in to search."}</p>}
		{others.length > 0 && <details open={own.length === 0 || undefined}><summary>{others.length} for something else</summary>{list(others)}</details>}
	</Panel>;
}

function GuestView({ button, offers, isAvailable }: { button: ReactNode; offers: readonly Offer[]; isAvailable: boolean }) {
	const router = useRouter();
	const url = usePageLocation().search as Readonly<Record<string, unknown>>;
	const decoded = decodeSearch(modes, url);
	const { mode, invalid } = decoded;
	// The center of a signed-in search is a system by its address, which visitors can't look up.
	const submitted: Draft = { ...decoded.draft, system: "" };
	const linked = splitPlace(url.at);
	const start = linked ?? (offers.find(offer => kindMode(offer.kind) === mode)?.request.center ?? sol).map(String) as unknown as Coordinates;
	const found: Problems = { ...invalid, ...(url.system !== undefined && !linked && { system: "Choosing a system by its name needs an account. Enter its coordinates." }) };
	const address = JSON.stringify([encodeSearch(mode, submitted), linked]);

	const [draft, setDraft] = useState(submitted);
	const [place, setPlace] = useState(start);
	const [problems, setProblems] = useState(found);
	const [shown, setShown] = useState(address);
	const [names, setNames] = useState<ReadonlyMap<string, string>>(new Map());
	const [picked, setPicked] = useState<string>();
	if (shown !== address) {
		setShown(address);
		setDraft(submitted);
		setPlace(start);
		setProblems(found);
	}

	const search = useMutation({ mutationFn: ({ kind, request }: Sent) => searchPublic(kind, request), networkMode: "always" });
	/** The question of the form that somebody sent last, and why it did not run. It outlives other searches. */
	const [asked, setAsked] = useState<{ question: Sent; failure?: PublicFailure }>();
	const own = asked?.question.page === address ? asked : undefined;
	// An answer to another page of the history says nothing about this one.
	const sent = search.variables?.page === address ? search.variables : undefined;
	const failure = sent ? search.error instanceof PublicFailure ? search.error : undefined : own?.failure;
	const question = sent ?? own?.question;
	const answer = sent && search.isSuccess ? search.data as Answer : undefined;
	const busy = search.isPending;
	const section = useRef<HTMLElement>(null);
	const status = useRef<HTMLDivElement>(null);
	const formId = useId();

	function run(question: Question, page = address) {
		// One at a time. Its button stays where it is, so that it keeps the focus.
		if (busy) return;
		section.current?.focus({ preventScroll: true });
		status.current?.scrollIntoView?.({ block: "nearest" });
		setPicked(undefined);
		const next = { ...question, page };
		if (!next.isOffer) setAsked({ question: next });
		search.mutate(next, { onError: error => {
			if (!next.isOffer && error instanceof PublicFailure) setAsked({ question: next, failure: error });
		} });
	}
	const pageOf = (item: Mode) => {
		const at = readPlace(place);
		return { ...encodeSearch(item, item === mode ? draft : carryDraft(mode, item, draft)), ...(at && { at: at.join(",") }) };
	};
	function edit(key: string, value: string) {
		setDraft({ ...draft, [key]: value });
		setProblems(Object.fromEntries(Object.entries(problems).filter(([name]) => name !== key && name !== "mode")));
	}
	function move(next: Coordinates) {
		setPlace(next);
		setPicked(undefined);
		setProblems(Object.fromEntries(Object.entries(problems).filter(([name]) => name !== "system")));
	}
	function submit(event: FormEvent<HTMLFormElement>) {
		event.preventDefault();
		if (busy) return;
		const { values, problems } = readDraft(mode, draft);
		const center = readPlace(place);
		const found: Problems = { ...problems, ...(!center && { system: "Enter three numbers from -100,000 to 100,000." }) };
		setProblems(found);
		if (focusProblem(event.currentTarget, mode, found)) return;
		if (!center) return void event.currentTarget.querySelector<HTMLElement>("[name=x]")?.focus();
		const page = pageOf(mode);
		const next = JSON.stringify([encodeSearch(mode, draft), splitPlace(page.at)]);
		if (next !== address) void router.navigate({ to: "/search", search: page, resetScroll: false });
		run({ ...publicRequest(mode, values, center), mode, values }, next);
	}

	const rows = answer && question ? question.mode.rows(answer, question.values) : [];
	const isLocal = (offer: Offer, at: Position) => offer.kind !== "systems" && kindMode(offer.kind) !== undefined && covers(offer, at);
	const next = question?.kind === "systems" ? centers(rows, at => offers.some(offer => isLocal(offer, at))) : [];
	const at = readPlace(place);
	const name = JSON.stringify(question?.request);
	return <>
		<Hero size="small" title="Search" lede={<p>{mode.about} A few searches are open to everyone. Sign in for all of them.</p>} actions={button}
			tabs={<ModeTabs modes={modes} mode={mode} href={item => router.buildLocation({ to: "/search", search: pageOf(item) }).href}
				open={item => void router.navigate({ to: "/search", search: pageOf(item), resetScroll: false })} />} />
		{!isAvailable && <Notice tone="warn">No search is open to visitors at the moment. Try again in a few minutes, or sign in.</Notice>}
		<SearchForm id={formId} mode={mode} draft={draft} problems={problems} edit={edit} submit={submit}
			fill={({ fields, ask }) => {
				setDraft({ ...draft, ...fields });
				setProblems({ ...Object.fromEntries(Object.entries(problems).filter(([name]) => !(name in fields) && name !== "mode")), ...ask && { [ask.key]: ask.problem } });
			}}
			place={<PlaceControl place={place} name={at && names.get(at.join(","))} problem={problems.system} change={move} />} />
		<section ref={section} tabIndex={-1} className="search-found" aria-label="Results">
			<div ref={status} className="search-status" role="status">
				{busy && sent ? <p>Searching…</p> : failure ? <Refusal key={failure.retryAt} failure={failure} /> :
					answer && question && <QueryStatus mode={question.mode} values={question.values} center={{ name: placeText(question.request.center), pending: false }}
						query={{ data: answer, dataUpdatedAt: search.submittedAt, error: null, fetchStatus: "idle", refetch: () => run(question) }} />}
				{picked && <p>The form now looks near {picked}. Choose what to search for there.</p>}
			</div>
			{sent?.isOffer && question && !busy && <div className="search-outdated"><Icon name="info" /><div>
				<p>{failure ? "You tried" : "Showing results for"} {about(question)}. Your original search is still in the form.</p><Facts request={question.request} /></div>
				{own && <Button onClick={() => { section.current?.focus({ preventScroll: true }); search.reset(); }}>Back to my question</Button>}</div>}
			{failure && question && !busy && <>
				<div className="search-recovery"><RetryButton key={failure.retryAt} failure={failure} retry={() => run(question)} /></div>
				<Alternatives failure={failure} asked={question} run={run} busy={busy} />
			</>}
			{busy && sent && <Panel><Loading label="Searching" lines={6} /></Panel>}
			{next.length > 0 && <Chips label="Look around one of these">{next.map(({ address, name, place }) => <Chip key={address} pressed={at?.join() === place.join()} onClick={() => {
				move(place.map(String) as unknown as Coordinates);
				setNames(previous => new Map(previous).set(place.join(","), name));
				setPicked(name);
			}}>{name}</Chip>)}</Chips>}
			{question && rows.length > 0 && <div className="search-results"><Results key={name} mode={question.mode} values={question.values} rows={rows} name={name} /></div>}
			{answer && question?.mode.extra?.(answer)}
		</section>
		{isAvailable && <OpenSearches offers={offers} mode={mode} place={at} run={run} busy={busy} />}
		<div className="search-coverage">
			<p>Based on what players have reported. Prices, services and people may have changed since.</p>
			{answer && <Limitations answer={answer} />}
		</div>
	</>;
}

/** Shows the sign-in page as ever on a server without a search for visitors. */
export function GuestSearch({ button, page }: { button: ReactNode; page: ReactNode }) {
	const { data, error, isPending, refetch } = useQuery({
		queryKey: ["public-search"], queryFn: ({ signal }) => listOffers(signal),
		// The API looks for changes once a minute.
		staleTime: 60_000, retry: false, refetchOnReconnect: false,
	});
	if (isPending) return <p role="status">Loading…</p>;
	if (data) return <GuestView button={button} {...data} />;
	if (!(error instanceof PublicFailure)) return page;
	return <>
		<Hero size="small" title="Search" lede={<p>A few searches are open to everyone. Sign in for all of them.</p>} actions={button} />
		<Empty icon="search" title={error.text.title} action={<RetryButton key={error.retryAt} failure={error} retry={() => void refetch()} />}>You can try again in {error.seconds ?? 5} seconds.</Empty>
	</>;
}
