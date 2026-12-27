import { Link, useNavigate, useParams, useSearch } from "@tanstack/react-router";
import { useMemo, useState, type ReactNode } from "react";
import { FeedHttpError } from "../feeds";
import { stationPlace } from "../bookmarks/api";
import { BookmarkButton } from "../bookmarks/button";
import { useSystemRecord } from "../system-directory";
import {
	Ago, Badge, ButtonLink, Choices, CopyButton, Empty, ErrorNotice, Facts, Field, Hero, Icon, Loading, Notice, Panel, Stat, StatStrip, StationArt, Table, Tabs, useChoice, useNow, useTab, type Column, type Tab,
} from "../ui";
import { milliseconds } from "../ui/time";
import { words } from "../words";
import type { WithHost } from "../orrery/hosts";
import { explain, useDepot, useStation, validId, type Body, type Module, type Offer, type StationRecord } from "./api";
import { shortName } from "./body-tree";
import { ConstructionPanel } from "./construction";
import { depotBuild, isSite } from "./construction-data";
import { access, arrival, count, isCarrier, portKind, portLook, portNoun, serviceList, siteLook, siteType, stationName, stationStates } from "./names";
import { mainStations, StationCard, StationCards, usePorts } from "./stations";
import { WithStance } from "../stances/button";
import styles from "./station-view.module.css";
import { canMove, coordinates, guessText, placeWord, placeWords, whereIs } from "./whereabouts";
import { SearchFailure } from "../search-api";

type Part = "construction" | "overview" | "market" | "outfitting" | "shipyard";
const credits = (value: number) => `${value.toLocaleString("en")}`;
const day = 86_400_000;

export function StationView() {
	const { id: raw } = useParams({ strict: false }) as { id?: string };
	const id = validId(raw);
	const query = useStation(id);
	const depot = useDepot(id);
	const seen = depot.data?.site;
	const missing = query.error instanceof FeedHttpError && query.error.status === 404 || query.error instanceof SearchFailure && query.error.reason === "invalid";
	if (!id) return <Unknown title="That is not a port" text="The address of this page should end in the number of a station, port or settlement. Search for it by its name instead." />;
	if (query.data) return <Station key={id} record={query.data} depot={depot} error={query.error} retry={() => void query.refetch()} />;
	if (query.isPending || (!query.error || missing) && depot.isPending) return <><Hero title="Loading…" seed={id} art={<StationArt />} /><Loading label="Loading the port" lines={6} /></>;
	// Only the commander's journal knows this one.
	if (seen) return <Station key={id} depot={depot} error={query.error} retry={() => void query.refetch()} record={{
		id, name: seen.identity?.station_name, type: siteType(seen.identity?.station_name), updated_at: seen.latest_observation?.observed_at,
		system: seen.identity?.system_name && seen.identity.system_address ? { name: seen.identity.system_name, address: seen.identity.system_address } : null,
	}} />;
	if (query.error && !missing)
		return <><Hero size="small" title="Port" /><ErrorNotice retry={() => { void query.refetch(); if (depot.error) void depot.refetch(); }}>The port could not be loaded. {explain(query.error)}</ErrorNotice></>;
	// The commander may have been there, so nobody can say that it is unknown.
	if (depot.error) return <><Hero size="small" title="Port" /><ErrorNotice retry={() => void depot.refetch()}>Nobody else has reported this port, and your own construction reports could not be loaded. {explain(depot.error)}</ErrorNotice></>;
	return <Unknown title="Nobody has reported this port" text="It gets a page as soon as somebody docks there or sees it." />;
}

const Unknown = ({ title, text }: { title: string; text: string }) => <><Hero size="small" title="Port" /><Empty title={title} icon="telescope" action={<ButtonLink to="/search" search={{ mode: "stations" } as never} icon="search">Search for a port</ButtonLink>}>{text}</Empty></>;

function Station({ record: reportedAs, depot, error, retry }: { record: StationRecord; depot: ReturnType<typeof useDepot>; error: unknown; retry: () => void }) {
	const build = depotBuild(depot.data);
	const site = isSite(reportedAs, build);
	const record = siteLook(reportedAs, site);
	const system = record.system ?? undefined;
	const around = useSystemRecord(system?.address);
	const now = useNow();
	const reported = milliseconds(record.updated_at);
	const ports = usePorts(around.data);
	// The list has the first 1,000 of a system, and this one has a report of its own.
	const placed = usePorts(useMemo(() => ({ stations: [reportedAs], bodies: around.data?.bodies }), [reportedAs, around.data?.bodies]))[0]!;
	const body = around.data?.bodies?.find(({ body_id }) => body_id === placed.body_id);
	const noun = portNoun(record);
	const tabs: Tab<Part>[] = [
		...site ? [{ id: "construction", label: "Construction", icon: "hard-hat" } as const] : [],
		{ id: "overview", label: "Overview", icon: "layout-grid" },
		{ id: "market", label: "Market", icon: "store", count: record.market?.length || undefined },
		...site && !record.modules?.length ? [] : [{ id: "outfitting", label: "Outfitting", icon: "wrench", count: record.modules?.length || undefined } as const],
		...site && !record.ships?.length ? [] : [{ id: "shipyard", label: "Shipyard", icon: "rocket", count: record.ships?.length || undefined } as const],
		...!site && build?.stage === "complete" ? [{ id: "construction", label: "Construction", icon: "hard-hat" } as const] : [],
	];
	const tab = useTab(tabs);
	const state = record.state && !site ? stationStates[record.state] ?? [words(record.state), "quiet" as const] : undefined;
	const others = ports.filter(({ id }) => id !== record.id);
	const name = stationName(record);
	return <>
		<Hero seed={name} title={<span className={styles.title}>{name}<CopyButton text={name} />
			{/* A bookmark keeps the position, which comes with the system. */}
			{(!system || !around.isPending) && <BookmarkButton place={stationPlace(record.id, name, system && { ...system, position: around.data?.position_ly })} />}</span>}
			art={<StationArt type={portLook(record)} built={site && build?.stage !== "complete" ? build?.progress ?? 0 : 1} />}
			eyebrow={<><span>{portKind(record)}</span>{state && <Badge tone={state[1]}>{state[0]}</Badge>}{site && build && <Badge tone={build.stage === "complete" ? "ok" : build.stage === "failed" ? "danger" : "info"}>{build.stage === "building" ? `${build.text} built` : build.stage === "delivered" ? "Everything delivered" : build.text}</Badge>}</>}
			lede={system ? <>In <Link to="/system/$address" params={{ address: system.address }}>{system.name}</Link>{body && <>, {placeWord(placed)} {shortName(body, system.name)}{placed.guess && " (worked out)"}</>}{record.arrival_ls != null && <>, {arrival(record.arrival_ls)} from arrival</>}.</> : "Nobody has reported which system it is in."}
			actions={system && <>
				<ButtonLink look="primary" icon="globe" to="/system/$address" params={{ address: system.address }}>Open {system.name}</ButtonLink>
				<ButtonLink icon="orbit" to="/explorer" search={{ system: system.address } as never}>Show on the galaxy map</ButtonLink>
				<ButtonLink icon="store" to="/search" search={{ system: system.address } as never}>Search markets nearby</ButtonLink>
			</>}
			strip={<StatStrip>
				<Stat label="From arrival" value={arrival(record.arrival_ls)} />
				<Stat label="Largest pad" value={record.largest_pad && words(record.largest_pad)} note={record.pads && Object.values(record.pads).some(Boolean) ? (["large", "medium", "small"] as const).filter(size => record.pads?.[size]).map(size => `${record.pads![size]} ${size}`).join(", ") : undefined} />
				<Stat label="Economy" value={record.economy && words(record.economy)} />
				<Stat label="Last report" value={reported === undefined ? undefined : <Ago time={record.updated_at} />} />
			</StatStrip>}
			tabs={<Tabs tabs={tabs} label={`Parts of the ${noun}`} />} />
		{Boolean(error) && <ErrorNotice retry={retry}>The {noun} could not be refreshed. {explain(error)} {record.system ? "This is what was loaded before." : "This is only what you saw yourself."}</ErrorNotice>}
		{site && build?.stage === "complete" && <Notice tone="ok">This site is finished. The new station has its own page once somebody docks there.{" "}
			{system && <Link to="/system/$address" params={{ address: system.address }} search={{ tab: "stations" } as never}>See all ports in {system.name}</Link>}</Notice>}
		{!site && !depot.data && Boolean(depot.error) && !isCarrier(record.type) && <ErrorNotice retry={() => void depot.refetch()}>Your construction reports could not be loaded, so this page cannot tell whether you saw this station being built. {explain(depot.error)}</ErrorNotice>}
		{tab === "construction" && <ConstructionPanel id={record.id} system={system?.address} build={build} depot={depot} />}
		{tab === "overview" && <>
			{isCarrier(record.type) && <Notice tone="quiet">Carriers move. It was here <Ago time={record.updated_at} unknown="at an unknown time" />.</Notice>}
			<Services record={record} />
			<Whereabouts station={placed} site={site} body={body} system={system} loaded={!!around.data} />
			<Panel title={`About the ${noun}`}><Facts facts={[
				[isCarrier(record.type) ? "Owner" : "Run by", record.faction && (isCarrier(record.type) ? record.faction : <WithStance kind="faction" name={record.faction} />)], ["Government", record.government && words(record.government)], ["Allegiance", record.allegiance && <WithStance kind="superpower" name={record.allegiance}>{words(record.allegiance)}</WithStance>],
				["Economies", record.economies?.length ? record.economies.map(words).join(", ") : record.economy && words(record.economy)],
				...record.docking_access ? [["Who may dock", access[record.docking_access] ?? words(record.docking_access)] as const] : [],
				["Last visit", record.docked_at && <Ago time={record.docked_at} />], ["Prices reported", record.market_at && <Ago time={record.market_at} />], ["Modules reported", record.modules_at && <Ago time={record.modules_at} />], ["Ships reported", record.ships_at && <Ago time={record.ships_at} />],
			].map(([label, value]) => [label as string, value])} /></Panel>
			{others.length > 0 && system && <section className={styles.section}>
				<header><h2>Also in {system.name}</h2><ButtonLink look="quiet" to="/system/$address" params={{ address: system.address }} search={{ tab: "stations" } as never}>All ports</ButtonLink></header>
				<StationCards>{mainStations(others).map(station => <StationCard key={station.id} station={station} record={around.data} />)}</StationCards>
			</section>}
		</>}
		{tab === "market" && <Market record={record} now={now} />}
		{tab === "outfitting" && <Outfitting record={record} now={now} />}
		{tab === "shipyard" && <Shipyard record={record} now={now} />}
	</>;
}

/** What to know for a visit, as far as it is known. On the ground that is the body, and in space the pad. */
function Whereabouts({ station, site, body, system, loaded }: { station: WithHost<StationRecord>; site: boolean; body?: Body; system?: { name: string; address: string }; loaded: boolean }) {
	const where = whereIs(station);
	if (!where) return null;
	const name = body && system ? <>
		{station.guess === "near" && "Near "}<Link to="/system/$address" params={{ address: system.address }} search={{ tab: "bodies" } as never}>{shortName(body, system.name)}</Link>
	</> : loaded && !canMove(station) && <span className={styles.quiet}>Reported without a planet</span>;
	const all: [label: string, value: ReactNode][] = where === "ground" ? [
		["Stands on", name], ["Gravity", body?.gravity_g != null && `${body.gravity_g.toLocaleString("en", { maximumFractionDigits: 2 })} g`],
		["Atmosphere", body?.atmosphere && words(body.atmosphere)], ["Latitude and longitude", coordinates(station)],
	] : [["Orbits", name], ["Largest pad", !site && station.largest_pad && words(station.largest_pad)]];
	const facts = all.filter(([, value]) => value);
	return facts.length > 0 && <Panel title={placeWords[where].label} note={body && station.guess && `${guessText(station.guess)}.`}><Facts facts={facts} /></Panel>;
}

function Services({ record }: { record: StationRecord }) {
	if (!record.services) return <Panel title="Services"><Empty title="Services unknown" icon="store">Nobody has docked here and reported what it offers.</Empty></Panel>;
	const list = serviceList(record.services);
	const tabs: Record<string, Part> = { market: "market", outfitting: "outfitting", shipyard: "shipyard" };
	return <Panel title="Services"><ul className={styles.services}>{list.map(({ id, label, icon, off }) => <li key={id} data-off={off || undefined}>
		<Icon name={icon} size="1.7rem" />{!off && tabs[id] ? <Link to="." resetScroll={false} search={((search: object) => ({ ...search, tab: tabs[id] })) as never}>{label}</Link> : <span>{label}{off && <span className="visually-hidden"> (not available)</span>}</span>}
	</li>)}</ul></Panel>;
}

/** When a list was reported, and whether to trust it. */
function Reported({ what, time, now }: { what: string; time?: string | null; now: number }) {
	const at = milliseconds(time);
	if (at === undefined) return <>Nobody knows when {what} were reported.</>;
	return <>Reported <Ago time={time} />.{now - at > 7 * day && ` ${words(what)} may have changed since.`}</>;
}

const price = (value?: number | null) => value ? credits(value) : value === 0 ? <span className={styles.quiet}>—<span className="visually-hidden">Not traded</span></span> : undefined;
const amount = (value?: number | null) => value ? value.toLocaleString("en") : value === 0 ? <span className={styles.quiet}>0</span> : undefined;

const offerKinds = [{ id: "all", label: "All" }, { id: "sells", label: "Sold here" }, { id: "buys", label: "Bought here" }] as const;
function Market({ record, now }: { record: StationRecord; now: number }) {
	const navigate = useNavigate();
	// The address keeps it for those who come back from a search.
	const { find } = useSearch({ strict: false }) as { find?: string | number };
	const [text, setText] = useState(() => String(find ?? ""));
	const look = (text: string) => {
		setText(text);
		void navigate({ to: ".", search: ((search: object) => ({ ...search, find: text.trim() || undefined })) as never, replace: true, resetScroll: false });
	};
	const show = useChoice(offerKinds, "show");
	const offers = record.market ?? [];
	const system = record.system?.address;
	const columns = useMemo((): Column<Offer>[] => [
		{ id: "commodity", label: "Commodity", value: row => row.commodity, cell: row => <span className={styles.goods}><span><strong>{row.commodity}</strong>{row.rare && <Badge tone="accent" icon="gem">Rare</Badge>}</span>{row.category && <small>{words(row.category)}</small>}</span> },
		{ id: "buy", label: "You pay", end: true, value: row => row.buy_price || undefined, cell: row => price(row.buy_price) },
		{ id: "supply", label: "In stock", end: true, descending: true, value: row => row.supply, cell: row => amount(row.supply) },
		{ id: "sell", label: "You get", end: true, descending: true, value: row => row.sell_price || undefined, cell: row => price(row.sell_price) },
		{ id: "demand", label: "In demand", end: true, descending: true, value: row => row.demand, cell: row => amount(row.demand) },
		{ id: "find", label: "Elsewhere", end: true, cell: row => <Link to="/search" search={{ commodity: row.commodity, system } as never}>Compare nearby<span className="visually-hidden"> prices of {row.commodity}</span></Link> },
	], [system]);
	if (!offers.length) return <Panel title="Market"><Empty title={record.services && !record.services.includes("market") ? "No market here" : "No prices reported"} icon="store"
		action={system && <ButtonLink to="/search" search={{ system } as never} icon="search">Search markets nearby</ButtonLink>}>{record.services && !record.services.includes("market") ? `This ${portNoun(record)} has no commodity market.` : "Prices appear here once somebody opens the market."}</Empty></Panel>;
	const wanted = text.trim().toLowerCase();
	const rows = offers.filter(offer => (show === "all" || (show === "sells" ? offer.supply : offer.demand)) && (!wanted || `${offer.commodity} ${offer.category ?? ""}`.toLowerCase().includes(wanted)));
	return <Panel title="Market" note={<><Reported what="prices" time={record.market_at} now={now} /> In credits per ton.</>}>
		<div className={styles.tools}>
			<Field label="Find a commodity"><input type="search" value={text} onChange={event => look(event.target.value)} placeholder="Name or kind" /></Field>
			<Choices choices={offerKinds} label="Offers to show" name="show" />
		</div>
		<Table label="Commodities" columns={columns} rows={rows} rowKey={row => row.commodity} sort={["commodity"]} remember={`${record.id} market`} empty={<Empty title="Nothing matches" icon="search">Try another name, or show all offers.</Empty>} />
		{record.prohibited?.length ? <p className={styles.quiet}>Prohibited here: {record.prohibited.join(", ")}.</p> : null}
	</Panel>;
}

/** Each module once, with the sizes and ratings that are for sale. */
export function moduleGroups(modules: readonly (Module | string)[]) {
	const groups = new Map<string, Map<string, { ship?: string; variants: string[] }>>();
	for (const item of modules) {
		const module: Module = typeof item === "string" ? { name: item } : item;
		const category = module.category ? words(module.category) : "Modules";
		const group = groups.get(category) ?? groups.set(category, new Map()).get(category)!;
		const name = module.ship ? `${module.name} (${module.ship})` : module.name;
		const entry = group.get(name) ?? group.set(name, { variants: [] }).get(name)!;
		const variant = `${module.class ?? ""}${module.rating ?? ""}`;
		if (variant && !entry.variants.includes(variant)) entry.variants.push(variant);
	}
	return [...groups].map(([category, entries]) => ({ category, modules: [...entries].map(([name, { variants }]) => ({ name, variants })) }));
}

function Outfitting({ record, now }: { record: StationRecord; now: number }) {
	const groups = useMemo(() => moduleGroups(record.modules ?? []), [record.modules]);
	const lacks = record.services && !record.services.includes("outfitting");
	if (!groups.length) return <Panel title="Outfitting"><Empty title={lacks ? "No outfitting here" : "No modules reported"} icon="wrench" action={record.system && <ButtonLink to="/search" search={{ mode: "stations", system: record.system.address } as never} icon="search">Find ports nearby</ButtonLink>}>
		{lacks ? `This ${portNoun(record)} sells no modules.` : "They appear here once somebody opens outfitting."}</Empty></Panel>;
	return <>
		<p className={styles.quiet}><Reported what="modules" time={record.modules_at} now={now} /> The number is the size and the letter the rating, where A is the best.</p>
		{groups.map(({ category, modules }) => <Panel key={category} look="solid" title={category} note={count(modules.length, "module")}>
			<ul className={styles.modules}>{modules.map(({ name, variants }) => <li key={name}><strong>{name}</strong><span>{variants.map(variant => <b key={variant}>{variant}</b>)}</span></li>)}</ul></Panel>)}
	</>;
}

function Shipyard({ record, now }: { record: StationRecord; now: number }) {
	const lacks = record.services && !record.services.includes("shipyard");
	if (!record.ships?.length) return <Panel title="Shipyard"><Empty title={lacks ? "No shipyard here" : "No ships reported"} icon="rocket" action={record.system && <ButtonLink to="/search" search={{ mode: "stations", system: record.system.address } as never} icon="search">Find ports nearby</ButtonLink>}>
		{lacks ? `This ${portNoun(record)} sells no ships.` : "They appear here once somebody opens the shipyard."}</Empty></Panel>;
	return <Panel title="Shipyard" note={<Reported what="ships" time={record.ships_at} now={now} />}>
		<ul className={styles.ships}>{record.ships.map(ship => <li key={ship}><Icon name="rocket" size="1.4rem" />{ship}</li>)}</ul></Panel>;
}
