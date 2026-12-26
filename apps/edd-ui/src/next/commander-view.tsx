import { Link } from "@tanstack/react-router";
import { useContext, useEffect, useState, type ReactNode } from "react";
import { sessionContext } from "./access";
import { journalContext, SharedVoice } from "./events";
import { validAddress } from "./explorer/url-state";
import { FeedHttpError, forCommander, ReaderRefused, readJson, time, type Numeric } from "./feeds";
import { Metrics } from "./shared";
import { heldFor, UnsoldData, unsoldDataPath, unsoldStringKeys, type UnsoldDataView } from "./unsold-data";

type Age = {
	source_age_seconds?: Numeric | null;
	source_age_status?: string;
	receipt_age_seconds?: Numeric | null;
	receipt_age_status?: string;
	stale?: boolean | null;
};
type Observation = Age & { source?: string; observed_at?: string; source_time_status?: string };
type Evidence = { observation?: Observation; event_kind?: string };
type System = { system_name?: string; system_address?: string };
type Gap = { transport_gap?: boolean };
type Policy = { version?: Numeric; basis?: string; max_age_seconds?: Numeric };
type Location = Gap & {
	confirmed_location?: System & { star_pos_ly?: Numeric[]; observation?: Observation };
	location_confidence?: string;
	parser_version?: string;
	unknown_events?: Numeric;
	malformed_events?: Numeric;
	warnings?: string[];
};
const categories = ["Raw", "Manufactured", "Encoded"] as const;
type Category = typeof categories[number];
type Inventory = Gap & {
	materials?: Partial<Record<Category, Record<string, Numeric>>>;
	category_status?: Partial<Record<Category, Age & { complete?: boolean; confidence?: string }>>;
	category_complete?: Partial<Record<Category, boolean>>;
};
type Opportunities = Gap & {
	system_address?: string;
	opportunities?: {
		body_name?: string; body_id?: string; biological_signals?: Numeric; was_mapped?: boolean;
		footfall_status?: string; observed_at?: string; explanation?: string;
	}[];
	caveat?: string;
};
type Scan = {
	planet_class?: string; star_type?: string; landable?: boolean; atmosphere_type?: string;
	temperature_k?: Numeric; distance_from_arrival_ls?: Numeric; was_discovered?: boolean;
	was_mapped?: boolean; was_footfalled?: boolean; evidence?: Evidence;
};
type Body = {
	body_name?: string; body_id?: string; identity?: { body_id?: string }; basis?: string; evidence?: Evidence;
	dossier?: {
		body_name?: string; scan?: Scan;
		signal_reports?: {
			evidence?: Evidence; truncated?: boolean;
			signals?: { display_name?: string; canonical_type?: string; category?: string; count?: Numeric }[];
		}[];
	};
};
type Bodies = Gap & {
	system?: System; journal_coverage?: { complete?: boolean; truncated?: boolean };
	selected_target?: { status?: string }; current_body?: Body; last_scanned_body?: Body;
};

type Value = Numeric | boolean | null | undefined;
type Field = [string, Value];
function display(value: Value) {
	if (value == null) return "Unknown";
	if (typeof value === "boolean") return value ? "Yes" : "No";
	return String(value);
}
function label(value?: string, labels: Record<string, string> = {}) {
	return value == null ? "Unknown" : Object.hasOwn(labels, value) ? labels[value] : value.replaceAll("_", " ");
}
/** A whole number of seconds in at most two units, such as "2 d 3 h". */
export function duration(value: Numeric) {
	const seconds = Math.floor(Number(value));
	if (!Number.isFinite(seconds) || seconds < 0) return "Unknown";
	if (seconds < 60) return `${seconds} s`;
	const minutes = Math.floor(seconds / 60);
	if (minutes < 60) return `${minutes} min`;
	const hours = Math.floor(minutes / 60);
	return hours < 24 ? `${hours} h ${minutes % 60} min` : `${Math.floor(hours / 24)} d ${hours % 24} h`;
}
/**
 * A response with its ages moved forward by the time since it was fetched. An
 * unknown age stays unknown. An observation that was within the reported policy
 * becomes stale once its source age passes the maximum; unknown staleness stays unknown.
 */
export function advanceAges<T>(view: T, elapsed: number): T {
	const policy = (view as { freshness_policy?: Policy | null } | null)?.freshness_policy;
	const limit = policy?.max_age_seconds;
	const max = typeof limit === "number" || (typeof limit === "string" && /^\d+$/.test(limit)) ? Number(limit) : NaN;
	const supported = (policy?.version === 1 || policy?.version === "1") && policy.basis === "source_observation_age"
		&& Number.isInteger(max) && max > 0 && max <= 0xffff_ffff;
	const known = (seconds: unknown, status: unknown): seconds is Numeric => seconds != null && (status == null || status === "known");
	function advance(value: unknown): unknown {
		if (Array.isArray(value)) return value.map(advance);
		if (value === null || typeof value !== "object") return value;
		const next: Record<string, unknown> = {};
		for (const [key, child] of Object.entries(value)) next[key] = advance(child);
		if (!supported && typeof next.stale === "boolean") next.stale = null;
		if (known(next.receipt_age_seconds, next.receipt_age_status)) {
			next.receipt_age_seconds = Number(next.receipt_age_seconds) + elapsed;
		}
		if (known(next.source_age_seconds, next.source_age_status)) {
			next.source_age_seconds = Number(next.source_age_seconds) + elapsed;
			if (next.stale === false && Math.floor(Number(next.source_age_seconds)) > max) next.stale = true;
		}
		return next;
	}
	return advance(view) as T;
}
function age(seconds?: Numeric | null, status?: string) {
	if (seconds != null && (status == null || status === "known")) return duration(seconds);
	if (status === "future_timestamp") return "Unknown (future timestamp)";
	if (status === "out_of_range") return "Unknown (out of range)";
	return "Unknown";
}
function ages(value?: Age, prefix?: string): Field[] {
	return [
		[prefix ? `${prefix} source age` : "Source age", age(value?.source_age_seconds, value?.source_age_status)],
		[prefix ? `${prefix} receipt age` : "Receipt age", age(value?.receipt_age_seconds, value?.receipt_age_status)],
	];
}
function evidenceFields(value?: Observation): Field[] {
	return [
		["Source", label(value?.source, { private_journal: "Private journal" })],
		["Source time", value?.source_time_status === "invalid" ? "Unknown (invalid timestamp)" : value?.observed_at],
		...ages(value),
		["Stale under source-age policy", value?.stale],
	];
}
const gap = (value?: boolean) => value === true ? "Incomplete (gap detected)" : display(value);

function Fields({ values }: { values: Field[] }) {
	return <Metrics values={values.map(([name, value]) => [name, display(value)])} />;
}
/** The location's own clocks in one line, separate from when this page last fetched them. */
function LocationFreshness({ view }: { view: Location }) {
	const observation = view.confirmed_location?.observation;
	const clock = (seconds?: Numeric | null, status?: string) => {
		const text = age(seconds, status);
		return text.startsWith("Unknown") ? text.replace("Unknown", "time unknown") : `${text} ago`;
	};
	return <p className="note" data-freshness="location">
		{view.confirmed_location == null ? "No confirmed location, so its age is unknown" : <>
			Location observed {observation?.source_time_status === "invalid" ? "time unknown (invalid timestamp)"
				: clock(observation?.source_age_seconds, observation?.source_age_status)}
			{" · "}received {clock(observation?.receipt_age_seconds, observation?.receipt_age_status)}
			{" · "}{observation?.stale == null ? "staleness unknown"
				: observation.stale ? "stale under source-age policy" : "within source-age policy"}
		</>}
		{view.transport_gap === true ? " · journal gap detected, so later movement may be missing"
			: view.transport_gap == null && " · journal gaps unknown"}
	</p>;
}
/** Opens other pages at the confirmed system. An unknown or invalid address has nowhere to open. */
function LocationShortcuts({ system }: { system?: string | null }) {
	if (!system || !validAddress(system)) return null;
	return <p className="controls">
		<Link to="/system/$address" params={{ address: system }}>Open system page</Link>
		<Link to="/explorer" search={{ system }}>Explore system</Link>
		<Link to="/search" search={{ mode: "stations", system }}>Find nearby stations</Link>
	</p>;
}
function ConfirmedLocation({ view }: { view: Location }) {
	const location = view.confirmed_location;
	return <Fields values={[
		["System", location?.system_name],
		["System address", location?.system_address],
		["Coordinates (ly)", location?.star_pos_ly?.map(display).join(", ")],
		["Location confidence", label(view.location_confidence, {
			unknown: "Unknown", incomplete_prefix: "Incomplete", last_confirmed_observation: "Last confirmed observation",
		})],
		...evidenceFields(location?.observation),
		["Transport gap", gap(view.transport_gap)],
		["Parser version", view.parser_version],
		["Unsupported events", view.unknown_events],
		["Malformed events", view.malformed_events],
		["Parser warnings", view.warnings?.length === 0 ? "None reported" : view.warnings?.join(", ")],
	]} />;
}
function MaterialInventory({ view }: { view: Inventory }) {
	const [filter, setFilter] = useState("");
	const query = filter.trim().toLowerCase();
	const observed = categories.map(category => view.materials?.[category]).filter(value => value != null);
	const names = observed.flatMap(value => Object.keys(value));
	const matches = names.filter(name => name.toLowerCase().includes(query));
	return <>
		<div className="controls">
			<label>Filter materials <input type="search" value={filter} onChange={event => setFilter(event.target.value)} /></label>
			<span role="status">{observed.length === 0 ? "No materials observed yet"
				: query ? `${matches.length} of ${names.length} materials match` : `${names.length} materials listed`}</span>
		</div>
		{categories.map(category => <MaterialCategory key={category} category={category} view={view} query={query} />)}
	</>;
}
function MaterialCategory({ category, view, query }: { category: Category; view: Inventory; query: string }) {
	const status = view.category_status?.[category];
	const complete = view.category_complete?.[category];
	const materials = view.materials?.[category];
	const counts = materials == null ? null : Object.entries(materials);
	// The journal's own names, as displayed. Only the name is matched, never the count.
	const matches = counts?.filter(([name]) => name.toLowerCase().includes(query)) ?? [];
	const [open, setOpen] = useState<boolean>();
	const incomplete = status?.confidence === "incomplete" || status?.complete === false || complete === false || view.transport_gap === true;
	const confirmed = status?.confidence === "complete_applied_prefix" || status?.complete === true || complete === true;
	const completeness = incomplete ? "Incomplete" : confirmed ? "Complete for applied journal" : "Unknown";
	const summary = counts == null ? "Not observed" : counts.length === 0 ? "Observed empty"
		: !query ? "" : matches.length === 0 ? "No match" : `${matches.length} of ${counts.length} match`;
	return <details open={open ?? Boolean(counts?.length)}>
		<summary onClick={event => {
			event.preventDefault();
			setOpen(!event.currentTarget.parentElement?.hasAttribute("open"));
		}}>{[category, completeness, summary, status?.stale && "Stale"].filter(Boolean).join(" · ")}</summary>
		<Fields values={[...ages(status), ["Stale under source-age policy", status?.stale]]} />
		{matches.length > 0 ? <Fields values={matches} />
			: Boolean(counts?.length) && <p className="note">No material in this category matches the filter.</p>}
	</details>;
}
function ExplorationOpportunities({ view, now }: { view: Opportunities; now: number }) {
	return <>
		<Fields values={[["System address", view.system_address], ["Transport gap", gap(view.transport_gap)]]} />
		{(view.system_address == null || view.opportunities == null) ? <p className="note">Not observed</p>
			: view.opportunities.length === 0 && <p className="note">No opportunities reported for this system.</p>}
		{view.opportunities?.map((item, index) => <div className="commander-entry" key={item.body_id ?? index}>
			<h3>{display(item.body_name)}</h3>
			<Fields values={[
				["Body ID", item.body_id], ["Biological signals", item.biological_signals], ["Reported mapped", item.was_mapped],
				["Footfall", label(item.footfall_status, {
					reported_present: "Reported present", reported_absent: "Reported absent",
					unreliable_populated_system: "Unreliable in populated system",
					unknown_population: "Unknown population", unknown: "Unknown",
				})],
				["Source time", item.observed_at], ["Source age", heldFor(item.observed_at, now)],
			]} />
			{item.explanation && <p className="note">{item.explanation}</p>}
		</div>)}
		{view.caveat && <p className="note">{view.caveat}</p>}
	</>;
}
function BodyContext({ view }: { view: Bodies }) {
	const coverage = view.journal_coverage;
	return <>
		<Fields values={[
			["System", view.system?.system_name], ["System address", view.system?.system_address],
			["Transport gap", gap(view.transport_gap)],
			["Journal coverage", coverage?.complete === false ? "Incomplete" : coverage?.complete],
			["Coverage truncated", coverage?.truncated],
			["Selected target", view.selected_target?.status === "unsupported" ? "Not observed by journal" : "Unknown"],
		]} />
		<BodyDetails title="Current body" body={view.current_body} />
		<BodyDetails title="Last scanned body" body={view.last_scanned_body} />
	</>;
}
function BodyDetails({ title, body }: { title: string; body?: Body }) {
	const scan = body?.dossier?.scan;
	const reports = body?.dossier?.signal_reports;
	return <div className="commander-entry">
		<h3>{title}</h3>
		{body == null ? <p className="note">Not observed</p> : <>
			<Fields values={[
				["Name", body.body_name ?? body.dossier?.body_name], ["Body ID", body.identity?.body_id ?? body.body_id],
				["Reference basis", label(body.basis)], ...evidenceFields(body.evidence?.observation),
			]} />
			{scan == null ? <p className="note">Scan not observed</p> : <Fields values={[
				["Planet class", scan.planet_class], ["Star type", scan.star_type], ["Landable", scan.landable],
				["Atmosphere type", scan.atmosphere_type], ["Temperature (K)", scan.temperature_k],
				["Distance from arrival (ls)", scan.distance_from_arrival_ls], ["Reported discovered", scan.was_discovered],
				["Reported mapped", scan.was_mapped], ["Reported footfall", scan.was_footfalled],
				...ages(scan.evidence?.observation, "Scan"),
			]} />}
			{!reports?.length && <p className="note">Signal reports not observed</p>}
			{reports?.map((report, index) => <div key={index}>
				<h4>Signals · {display(report.evidence?.event_kind)}{report.truncated && " · Incomplete (truncated)"}</h4>
				{report.signals == null ? <p className="note">Signal counts unknown</p>
					: report.signals.length === 0 ? <p className="note">Observed empty signal report</p>
					: <Fields values={report.signals.map(signal => [
						signal.display_name ?? signal.canonical_type ?? signal.category ?? "Unknown signal", signal.count,
					])} />}
			</div>)}
		</>}
	</div>;
}

const sections = [
	["context", "Confirmed location"],
	["inventory", "Material inventory"],
	["opportunities", "Exploration opportunities"],
	["body-context", "Body context"],
	["unsold-data", "Unsold data"],
] as const;
type Payloads = {
	context: Location; inventory: Inventory; opportunities: Opportunities; "body-context": Bodies;
	"unsold-data": UnsoldDataView;
};
const paths: Record<keyof Payloads, string> = {
	context: "/v1/dashboard/commander/context",
	inventory: "/v1/dashboard/commander/inventory",
	opportunities: "/v1/dashboard/commander/opportunities",
	"body-context": "/v1/dashboard/commander/body-context",
	"unsold-data": unsoldDataPath,
};
type Results = { [K in keyof Payloads]?: { data?: Payloads[K]; error?: string; updated?: number } };

const stringKeys = new Set([
	"system_address", "body_id", "sequence", "source_sequence",
	"evidence_change_sequence", "received_through", "processed_through",
]);
const keys = (name: keyof Payloads) => name === "unsold-data" ? unsoldStringKeys : stringKeys;
const relevantEvents = new Set([
	"Location", "FSDJump", "CarrierJump", "StartJump", "Docked",
	"Materials", "MaterialCollected", "MaterialDiscarded", "MaterialTrade",
	"Synthesis", "EngineerCraft", "MissionCompleted",
	"Scan", "FSSDiscoveryScan", "FSSBodySignals", "SAASignalsFound", "SAAScanComplete",
	"ApproachBody", "Touchdown", "Liftoff", "LeaveBody", "SupercruiseExit", "ExplorationOpportunity",
	"ScanOrganic", "SellExplorationData", "MultiSellExplorationData", "SellOrganicData", "Died", "Resurrect",
	"Embark", "Disembark", "LaunchSRV", "DockSRV", "SRVDestroyed", "JoinACrew", "ClearSavedGame", "NewCommander",
]);

function failure(name: keyof Payloads, error: unknown) {
	// An API older than the unsold-data alias answers 404; the other sections keep working.
	if (name === "unsold-data" && error instanceof FeedHttpError && error.status === 404) {
		return "Not available from this API version.";
	}
	if (error instanceof FeedHttpError && (error.code === "journal_index_rebuilding" || error.code === "journal_index_unavailable")) {
		return "Journal index is catching up. Retrying automatically.";
	}
	return "Unavailable. Retrying automatically.";
}

function useCommander() {
	const { token, commander, onRefused } = useContext(sessionContext);
	const subscribe = useContext(journalContext);
	const [results, setResults] = useState<Results>({});
	useEffect(() => {
		let inFlight: AbortController | undefined;
		let timer: ReturnType<typeof setTimeout> | undefined;
		let stopped = false;
		let refreshSoon = false;
		const visible = () => !stopped && !document.hidden;
		const schedule = (delay: number) => {
			clearTimeout(timer);
			timer = setTimeout(() => void refresh(), delay);
		};
		async function refresh() {
			if (!visible() || inFlight) return;
			clearTimeout(timer);
			refreshSoon = false;
			const controller = new AbortController();
			inFlight = controller;
			const { signal } = controller;
			await Promise.all(sections.map(async ([name]) => {
				try {
					const data = await readJson<Payloads[typeof name]>(forCommander(paths[name], commander), signal, token, keys(name));
					if (visible() && !signal.aborted) {
						setResults(previous => ({
							...previous,
							[name]: data == null ? { ...previous[name], error: "Unavailable. Retrying automatically." } : { data, updated: Date.now() / 1000 },
						}));
					}
				} catch (error) {
					if (!visible() || signal.aborted) return;
					if (error instanceof ReaderRefused) {
						stopped = true;
						controller.abort();
						onRefused?.();
						return;
					}
					setResults(previous => ({ ...previous, [name]: { ...previous[name], error: failure(name, error) } }));
				}
			}));
			inFlight = undefined;
			if (visible()) schedule(signal.aborted ? 0 : refreshSoon ? 1000 : 60000);
		}
		function visibilityChanged() {
			clearTimeout(timer);
			if (visible()) void refresh();
			else inFlight?.abort();
		}
		const unsubscribe = subscribe(message => {
			if (!visible() || refreshSoon) return;
			if (message.type !== "snapshot" && message.type !== "lagged"
				&& !(message.type === "event" && relevantEvents.has(message.event.kind))) return;
			refreshSoon = true;
			if (!inFlight) schedule(1000);
		});
		document.addEventListener("visibilitychange", visibilityChanged);
		void refresh();
		return () => {
			stopped = true;
			clearTimeout(timer);
			inFlight?.abort();
			unsubscribe();
			document.removeEventListener("visibilitychange", visibilityChanged);
		};
	}, [token, commander, onRefused, subscribe]);
	return results;
}

/** The current time in milliseconds, renewed often enough for displayed ages to advance between refreshes. */
function useNow() {
	const [, tick] = useState(0);
	useEffect(() => {
		const update = () => { if (!document.hidden) tick(value => value + 1); };
		const timer = setInterval(update, 10000);
		document.addEventListener("visibilitychange", update);
		return () => {
			clearInterval(timer);
			document.removeEventListener("visibilitychange", update);
		};
	}, []);
	return Date.now();
}

function CommanderSections() {
	const results = useCommander();
	const now = useNow();
	const sinceFetch = (updated?: number) => Math.max(0, now / 1000 - (updated ?? 0));
	function view<K extends keyof Payloads>(name: K): Payloads[K] | undefined {
		const result = results[name];
		return result?.data && advanceAges(result.data as Payloads[K], sinceFetch(result.updated));
	}
	const location = view("context");
	const inventory = view("inventory");
	const opportunities = view("opportunities");
	const bodies = view("body-context");
	const unsold = view("unsold-data");
	const content: Record<keyof Payloads, ReactNode> = {
		context: location && <><LocationFreshness view={location} />
			<LocationShortcuts system={location.confirmed_location?.system_address} /><ConfirmedLocation view={location} /></>,
		inventory: inventory && <MaterialInventory view={inventory} />,
		opportunities: opportunities && <ExplorationOpportunities view={opportunities} now={now} />,
		"body-context": bodies && <BodyContext view={bodies} />,
		"unsold-data": unsold && <UnsoldData view={unsold} now={now} />,
	};
	return <div className="commander-grid">
		{sections.map(([name, title]) => {
			const result = results[name];
			// A successful fetch says nothing about the age of what it returned.
			const state = !result ? "Loading…" : !result.error ? "Last refresh succeeded"
				: result.data ? `Showing last available data · ${result.error}` : result.error;
			return <section key={name} className="panel" aria-labelledby={`commander-${name}`}>
				<h2 id={`commander-${name}`}>{title}</h2>
				<p className="feed-status">
					<span role="status" title={state}>{state}</span>
					{result?.updated == null ? <span>Not fetched yet</span>
						: <span title={time(result.updated)}>Fetched {duration(sinceFetch(result.updated))} ago</span>}
				</p>
				{content[name]}
			</section>;
		})}
	</div>;
}

export function CommanderView() {
	const { revision } = useContext(sessionContext);
	return <>
		<h1>Commander</h1>
		<SharedVoice />
		<CommanderSections key={revision} />
	</>;
}
