import { useContext, useEffect, useState, type ReactNode } from "react";
import { sessionContext } from "./access";
import { journalContext } from "./events";
import { FeedHttpError, ReaderRefused, readJson, time, type Numeric } from "./feeds";
import { Metrics } from "./shared";
import { UnsoldData, unsoldDataPath, unsoldStringKeys, type UnsoldDataView } from "./unsold-data";

type Age = {
	source_age_seconds?: Numeric | null;
	source_age_status?: string;
	receipt_age_seconds?: Numeric | null;
	receipt_age_status?: string;
	stale?: boolean;
};
type Observation = Age & { source?: string; observed_at?: string; source_time_status?: string };
type Evidence = { observation?: Observation; event_kind?: string };
type System = { system_name?: string; system_address?: string };
type Gap = { transport_gap?: boolean };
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
function age(seconds?: Numeric | null, status?: string) {
	if (seconds != null && (status == null || status === "known")) return `${seconds} s`;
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
	return <>{categories.map(category => <MaterialCategory key={category} category={category} view={view} />)}</>;
}
function MaterialCategory({ category, view }: { category: Category; view: Inventory }) {
	const status = view.category_status?.[category];
	const complete = view.category_complete?.[category];
	const materials = view.materials?.[category];
	const counts = materials == null ? null : Object.entries(materials);
	const [open, setOpen] = useState<boolean>();
	const incomplete = status?.confidence === "incomplete" || status?.complete === false || complete === false || view.transport_gap === true;
	const confirmed = status?.confidence === "complete_applied_prefix" || status?.complete === true || complete === true;
	const completeness = incomplete ? "Incomplete" : confirmed ? "Complete for applied journal" : "Unknown";
	const summary = counts == null ? "Not observed" : counts.length === 0 ? "Observed empty" : "";
	return <details open={open ?? Boolean(counts?.length)}>
		<summary onClick={event => {
			event.preventDefault();
			setOpen(!event.currentTarget.parentElement?.hasAttribute("open"));
		}}>{[category, completeness, summary].filter(Boolean).join(" · ")}</summary>
		<Fields values={[...ages(status), ["Stale under source-age policy", status?.stale]]} />
		{counts && counts.length > 0 && <Fields values={counts} />}
	</details>;
}
function ExplorationOpportunities({ view }: { view: Opportunities }) {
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
				["Source time", item.observed_at],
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
	const { token, onRefused } = useContext(sessionContext);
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
					const data = await readJson<Payloads[typeof name]>(paths[name], signal, token, keys(name));
					if (visible() && !signal.aborted) {
						setResults(previous => ({
							...previous,
							[name]: data == null ? { error: "Unavailable. Retrying automatically." } : { data, updated: Date.now() / 1000 },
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
	}, [token, onRefused, subscribe]);
	return results;
}

function CommanderSections() {
	const results = useCommander();
	const content: Record<keyof Payloads, ReactNode> = {
		context: results.context?.data && <ConfirmedLocation view={results.context.data} />,
		inventory: results.inventory?.data && <MaterialInventory view={results.inventory.data} />,
		opportunities: results.opportunities?.data && <ExplorationOpportunities view={results.opportunities.data} />,
		"body-context": results["body-context"]?.data && <BodyContext view={results["body-context"].data} />,
		"unsold-data": results["unsold-data"]?.data && <UnsoldData view={results["unsold-data"].data} />,
	};
	return <div className="commander-grid">
		{sections.map(([name, title]) => {
			const result = results[name];
			const state = !result ? "Loading…" : !result.error ? "Current"
				: result.data ? `Showing last available data · ${result.error}` : result.error;
			return <section key={name} className="panel" aria-labelledby={`commander-${name}`}>
				<h2 id={`commander-${name}`}>{title}</h2>
				<p className="feed-status" title={state}>
					<span role="status">{state}</span><span>Updated {time(result?.updated)}</span>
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
		<CommanderSections key={revision} />
	</>;
}
