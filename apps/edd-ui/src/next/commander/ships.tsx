import { Link } from "@tanstack/react-router";
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import { shipValue, type OwnedShips, type ShipRow, type StoredModule } from "../commander-api";
import { blueprintName, moduleClass, moduleName } from "../names/modules";
import { shipName } from "../names/ships";
import { usePageLocation } from "../page-location";
import { Ago, Badge, Button, Empty, Field, Hero, Icon, Loading, ShipArt, Stat, StatStrip, Table, Tabs, useTab, type Column } from "../ui";
import styles from "./commander.module.css";
import { Loaded, PlaceLink, StationLink, Trust } from "./parts";
import { useRead } from "./reads";
import { count, credits, place, plural, shipTitle, short, span } from "./words";

type ShipPage = typeof import("./ship").Ship;
/** With the slots of all types of ships, which nothing else needs. */
const Ship = lazy<ShipPage>(() => import("./ship").then(({ Ship }) => ({ default: Ship }), () => ({
	default: () => <Empty title="This ship cannot be shown" icon="warning" action={<Button icon="refresh-cw" onClick={() => location.reload()}>Reload the page</Button>}>A part of the page did not load.</Empty>,
})));

const orders = { value: "Most valuable first", name: "By name", place: "By place" } as const;
type Order = keyof typeof orders;
const worth = (ship: ShipRow) => shipValue(ship)?.value ?? -1;
const byText = (of: (ship: ShipRow) => string) => (a: ShipRow, b: ShipRow) => of(a).localeCompare(of(b), "en", { numeric: true });
const compare: Readonly<Record<Order, (a: ShipRow, b: ShipRow) => number>> = {
	value: (a, b) => worth(b) - worth(a), name: byText(shipTitle), place: byText(ship => place({ star_system: ship.place.star_system, station_name: ship.place.station_name }) ?? "~"),
};

/** The fleet, the modules in storage, or one ship if the address names it. */
export function Ships() {
	const chosen: unknown = (usePageLocation().search as Record<string, unknown>).ship;
	const id = typeof chosen === "string" || typeof chosen === "number" ? String(chosen) : undefined;
	const opened = useRef(id);
	useEffect(() => {
		// Whoever comes back from a ship goes on from its card.
		if (!id && opened.current) document.getElementById(`ship-${opened.current}`)?.focus({ preventScroll: true });
		opened.current = id;
	}, [id]);
	return id ? <Suspense fallback={<Loading lines={12} />}><Ship key={id} id={id} moved={opened.current !== id} /></Suspense> : <Fleet />;
}

function Fleet() {
	const ships = useRead("ships");
	const rows = ships.data?.page.rows ?? [], active = rows.find(({ active }) => active);
	const tabs = [{ id: "fleet", label: "Fleet", count: rows.length > 0 && count(ships.data!.ships.total) }, { id: "modules", label: "Stored modules", count: ships.data?.stored_modules.last_listed && count(ships.data.stored_modules.total) }];
	const view = useTab(tabs, "view");
	const values = rows.flatMap(ship => shipValue(ship)?.value ?? []);
	const parked = rows.filter(({ place }) => place.kind !== "in_transit"), systems = new Set(parked.flatMap(({ place }) => place.star_system ?? []));
	const somewhere = parked.some(({ place }) => place.star_system === null);
	const total = values.reduce((sum, value) => sum + value, 0);
	return <>
		<Hero size="small" seed="hangar" title="Ships" art={rows.length > 0 && <span className={`${styles.hangar} ${styles.withTabs}`}><ShipArt type={(active ?? rows[0]).ship_type} /></span>}
			lede={rows.length > 0 && <>{plural(rows.length, "ship")}{systems.size > 0 && <> in {somewhere && "at least "}{plural(systems.size, "system")}</>}.</>}
			strip={rows.length > 0 && <StatStrip>
				<Stat label="Fleet value" value={values.length ? short(total) : null} unit="Cr" note={values.length < rows.length && values.length > 0 && `without ${plural(rows.length - values.length, "ship")} of unknown value`} />
				<Stat label="Flying now" value={active ? shipTitle(active) : null} />
				<Stat label="Stored modules" value={ships.data?.stored_modules.last_listed ? count(ships.data.stored_modules.total) : null} />
			</StatStrip>}
			tabs={<Tabs tabs={tabs} label="Ships" name="view" />} />
		{view === "fleet" ? <FleetGrid read={ships} /> : <Storage />}
	</>;
}

function FleetGrid({ read }: { read: ReturnType<typeof useRead<"ships">> }) {
	const [find, setFind] = useState("");
	const [order, setOrder] = useState<Order>("value");
	const rows = read.data?.page.rows;
	const query = find.trim().toLowerCase();
	const shown = useMemo(() => rows?.filter(ship => [shipTitle(ship), shipName(ship.ship_type, ship.ship_type_name), ship.ident, place(ship.place)].join(" ").toLowerCase().includes(query))
		.sort((a, b) => Number(b.active) - Number(a.active) || compare[order](a, b)), [rows, query, order]);
	return <>
		<Trust of={{ "your ships": read }} about="your ships" />
		<Loaded read={read} lines={10}>{data => !rows?.length ? <NoShips data={data} /> : <>
			{rows.length > 5 && <div className={styles.controls}>
				<Field label="Find a ship" hint={query ? `${shown!.length} of ${plural(rows.length, "ship")}` : "Name, type or place"}><input type="search" value={find} onChange={event => setFind(event.target.value)} /></Field>
				<Field label="Order"><select value={order} onChange={event => setOrder(event.target.value as Order)}>{Object.entries(orders).map(([id, label]) => <option key={id} value={id}>{label}</option>)}</select></Field>
			</div>}
			{shown!.length ? <ul className={styles.fleet}>{shown!.map(ship => <li key={ship.ship_id}><ShipCard ship={ship} /></li>)}</ul>
				: <Empty title="No ship matches" icon="search">Try a part of its name, its type or where it is.</Empty>}
			{data.ships.last_listed && <p className={styles.quiet}>The game last listed your stored ships <Ago time={data.ships.last_listed.source.observed_at} />, at <StationLink name={data.ships.last_listed.station_name} id={data.ships.last_listed.market_id} />.</p>}
		</>}</Loaded>
	</>;
}
const NoShips = ({ data }: { data: OwnedShips }) => data.ships.last_listed
	? <Empty title="You own no ships" icon="rocket">That is what the last shipyard said.</Empty>
	: <Empty title="No ships yet" icon="rocket">Board one, or open a shipyard in the game. Eddington then knows what you own.</Empty>;

function ShipCard({ ship }: { ship: ShipRow }) {
	const { kind, arrival_due_at } = ship.place;
	const value = shipValue(ship), where = place(ship.place);
	return <Link id={`ship-${ship.ship_id}`} to="/commander" search={{ tab: "ships", ship: ship.ship_id } as never} className={styles.shipCard} data-active={ship.active || undefined}>
		<ShipArt type={ship.ship_type} away={!ship.active} />
		<span className={styles.badges}>
			{ship.active && <Badge tone="accent" icon="rocket">Flying</Badge>}
			{kind === "in_transit" && <Badge tone="info" icon="route">On its way</Badge>}
			{ship.last_listing?.hot && <Badge tone="danger">Hot</Badge>}
			{ship.possibly_lost && <Badge tone="warn" icon="warning">May be lost</Badge>}
		</span>
		<strong>{shipTitle(ship)}</strong>
		<span className={styles.cardFacts}><span>{ship.name ? shipName(ship.ship_type, ship.ship_type_name) : "Unnamed"}</span><b>{value ? credits(value.value) : "Value unknown"}</b></span>
		<span className={styles.cardPlace}><Icon name="map-pin" /><span>{where ?? "Place unknown"}</span></span>
		{ship.last_listing?.hot && <small>Hot: there is a bounty on this ship.</small>}
		{kind === "in_transit" && arrival_due_at && <small>Due <Ago time={arrival_due_at} /></small>}
	</Link>;
}

const storedColumns: readonly Column<StoredModule>[] = [
	{ id: "name", label: "Module", value: row => moduleName(row.module, row.item, row.item_name), cell: row => <>{moduleName(row.module, row.item, row.item_name)}{row.hot && <> <Badge tone="danger">Hot</Badge></>}</> },
	{ id: "class", label: "Class", value: row => moduleClass(row.module), cell: row => moduleClass(row.module) || null },
	{ id: "engineering", label: "Engineering", value: row => row.engineering && blueprintName(row.engineering.blueprint_name), cell: row => row.engineering ? `${blueprintName(row.engineering.blueprint_name)}${row.engineering.level === null ? "" : `, grade ${row.engineering.level}`}` : "–" },
	{ id: "place", label: "Where", value: row => place(row), cell: row => row.in_transit ? "On its way" : place(row) && <PlaceLink at={row} /> },
	{ id: "price", label: "Price", value: row => row.buy_price === null ? null : Number(row.buy_price), cell: row => credits(row.buy_price), end: true, descending: true },
	{ id: "transfer", label: "Transfer", value: row => row.transfer_cost === null ? null : Number(row.transfer_cost), end: true,
		cell: row => row.transfer_cost === null ? null : Number(row.transfer_cost) === 0 && !Number(row.transfer_time_seconds) ? "Here" : `${credits(row.transfer_cost)} · ${span(row.transfer_time_seconds) ?? "time unknown"}` },
];

function Storage() {
	const read = useRead("storedModules");
	const [find, setFind] = useState("");
	const query = find.trim().toLowerCase(), rows = read.data?.page.rows ?? [];
	const found = useMemo(() => rows.filter(row => [moduleName(row.module, row.item, row.item_name), moduleClass(row.module), row.engineering && blueprintName(row.engineering.blueprint_name), place(row)].join(" ").toLowerCase().includes(query)), [rows, query]);
	const listed = read.data?.stored_modules.last_listed;
	return <>
		<Trust of={{ "your stored modules": read }} about="your stored modules" />
		<Loaded read={read} lines={8}>{() => <>
			{rows.length > 8 && <div className={styles.find}><Field label="Find a module" hint={query ? `${found.length} of ${plural(rows.length, "module")}` : "Name, class, engineering or place"}>
				<input type="search" value={find} onChange={event => setFind(event.target.value)} /></Field></div>}
			<Table label="Stored modules" columns={storedColumns} rows={found} rowKey={row => `${row.storage_slot} ${row.item} ${rows.indexOf(row)}`} sort={["name"]} limit={50}
				empty={query ? <Empty title="No module matches" icon="search" /> : <Empty title={listed ? "Nothing in storage" : "No stored modules yet"} icon="warehouse">{!listed && "Open outfitting in the game, and they show up here."}</Empty>} />
			{rows.some(({ hot }) => hot) && <p className={styles.quiet}>Hot modules were on a ship with a bounty.</p>}
			{listed && <p className={styles.quiet}>Transfers are to <StationLink name={listed.station_name} id={listed.market_id} />, where the game last listed them <Ago time={listed.source.observed_at} />.</p>}
		</>}</Loaded>
	</>;
}
