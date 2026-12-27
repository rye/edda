import "../src/next/styles/index.css";
import { planets } from "../src/next/orrery/looks";
import { createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { useState, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import shell from "../src/next/shell.module.css";
import {
	Ago, Badge, Banner, Button, ButtonLink, Chip, ChipLink, Chips, Choice, Choices, CopyButton, Empty, ErrorNotice, Facts, Field, FillBox, Grid, Has, Hero, Icon, Loading, MaterialGrade, MaterialKind, Medal, Menu,
	MenuItem, Meter, Notice, Panel, Rank, Ring, Scale, Segments, ShipArt, Slot, Slots, Star, Stat, StatStrip, StationArt, StationIcon, SystemName, Table, Tabs, Tile, Verdict, careers, materialGrades,
	materialKinds, starColors, useTab,
	type Career, type Column, type Grade, type IconName, type Kind, type Option, type StarClass, type Tab,
} from "../src/next/ui";
import { Planet, SystemArt } from "../src/next/ui/system-art";
import { LineChart, toggled, type Series } from "../src/next/ui/chart";
import { lucide } from "../src/next/ui/icons/lucide";
import { shipName, shipSymbols } from "../src/next/names/ships";

const day = 86_400_000, now = Date.now();
const parts: Tab[] = [{ id: "overview", label: "Overview" }, { id: "bodies", label: "Bodies", count: 22 }, { id: "stations", label: "Stations", count: 4 }, { id: "materials", label: "Materials" }];
const sections: Tab[] = [
	{ id: "summary", label: "Overview", icon: "layout-grid" }, { id: "ships", label: "Ships", icon: "rocket" }, { id: "stock", label: "Materials", icon: "gem" },
	{ id: "travel", label: "Travel", icon: "route" }, { id: "carrier", label: "Carrier", icon: "warehouse" }, { id: "ranks", label: "Ranks", icon: "trophy" },
];

interface Port { name: string; system: string; address: string; ly: number; ls: number | null; pad: string; price: number; seen: number }
const ports: Port[] = [
	{ name: "Calloway Dock", system: "Velloran Reach", address: "7207301546731", ly: 0, ls: 184, pad: "Large", price: 58_112, seen: now - 5 * day },
	{ name: "Merrin Hub", system: "Osk Tarrin", address: "7207301546732", ly: 8.42, ls: 1_920, pad: "Medium", price: 57_340, seen: now - .3 * day },
	{ name: "Ostrava Gate", system: "Hiluwa", address: "7207301546733", ly: 12.07, ls: null, pad: "Large", price: 61_005, seen: now - 40 * day },
	{ name: "Sable Terminal", system: "Praxis 41", address: "7207301546734", ly: 19.8, ls: 402, pad: "Large", price: 49_870, seen: now - 2 * day },
];
const columns: Column<Port>[] = [
	{ id: "name", label: "Station", value: port => port.name },
	{ id: "system", label: "System", value: port => port.system, cell: port => <SystemName name={port.system} address={port.address} /> },
	{ id: "ly", label: "Distance", value: port => port.ly, cell: port => `${port.ly.toFixed(1)} ly`, end: true },
	{ id: "ls", label: "From the star", value: port => port.ls, cell: port => port.ls === null ? null : `${port.ls.toLocaleString("en")} ls`, end: true },
	{ id: "pad", label: "Pad", cell: port => <Badge>{port.pad}</Badge> },
	{ id: "price", label: "Price", value: port => port.price, cell: port => `${port.price.toLocaleString("en")} Cr`, end: true, descending: true },
	{ id: "seen", label: "Updated", value: port => port.seen, cell: port => <Ago time={new Date(port.seen)} />, end: true, descending: true },
];

const wave = (id: string, label: string, color: number, base: number, swing: number, gap?: number): Series => ({ id, label, color,
	points: Array.from({ length: 31 }, (_, index) => [now - (30 - index) * day, index === gap ? null : base + swing * Math.sin(index / 3 + color) + index * swing / 12] as const) });
const prices = [wave("gold", "Gold", 1, 48_000, 2_600), wave("silver", "Silver", 2, 41_500, 1_800, 14), wave("palladium", "Palladium", 3, 52_500, 1_400)];
/** Only the changes, and then the last value again for today. */
const influence: Series[] = ([["Velloran Cooperative", 1, [38, 41, 36.5, 39, 43.8]], ["Free Haulers of Osk", 2, [33, 30.5, 31, 27, 24.1]], ["Praxis Logistics", 3, [12, 14, 17.5, 21, 22.6]], ["Red Lanterns", 5, [17, 14.5, 15, 13, 9.5]]] as const)
	.map(([label, color, values]) => ({ id: label, label, color, points: [...values.map((value, index) => [now - (30 - index * 6 - color % 3) * day, value] as const), [now, values[4]]] }));
const single: Series[] = [{ id: "visits", label: "Visits", color: 1, points: [[now - 3 * day, 4]] }];
const many = Array.from({ length: 10 }, (_, index) => wave(`${index}`, `Line ${index + 1}`, index + 1, 100 + index * 14, 5));
const percent = (value: number) => `${value.toFixed(1)}%`;
const wealth = [wave("balance", "Balance", 4, 5.2e8, 4.1e7)];

const spans: Option<number | "all">[] = [{ id: 30, label: "30 days" }, { id: 90, label: "90 days" }, { id: "all", label: "All", count: 7 }];
const stationTypes = ["coriolis", "orbis", "ocellus", "dodec", "asteroid_base", "outpost", "planetary_port", "settlement", "mega_ship", "fleet_carrier", "space_construction_depot", "unknown"];

const Sheet = ({ children, label }: { children: ReactNode; label: string }) => <figure style={{ display: "grid", justifyItems: "center", gap: ".4rem", textAlign: "center" }}>
	{children}<figcaption style={{ font: "500 .75rem/1.3 var(--font)", color: "var(--muted)" }}>{label}</figcaption></figure>;
const Row = ({ children, min = "6rem", align = "end" }: { children: ReactNode; min?: string; align?: "start" | "end" }) =>
	<div style={{ display: "grid", gap: "1.1rem .75rem", gridTemplateColumns: `repeat(auto-fill, minmax(${min}, 1fr))`, alignItems: align }}>{children}</div>;

const pilots = ["Harmless", "Mostly harmless", "Novice", "Competent", "Expert", "Master", "Dangerous", "Deadly", "Elite", "Elite I", "Elite II", "Elite III", "Elite IV", "Elite V"];

function Components() {
	const [choices, setChoices] = useState<ReadonlySet<string>>(new Set(["small"]));
	const [side, setSide] = useState("sell"), [aim, setAim] = useState("value");
	const part = useTab(parts), section = useTab(sections, "section");
	return <main className={shell.main}>
		<Hero eyebrow={<><Badge tone="accent" icon="map-pin">You are here</Badge><span>2,014 ly from Sol</span></>} title="Velloran Reach"
			lede="A K-type star with seven planets, one of them like Earth. 22 bodies are known, and nobody has reported a landing on three of them."
			actions={<><Button look="primary" icon="compass">Show on the map</Button><Button icon="search">Search nearby</Button><Button look="quiet" icon="copy">Copy name</Button></>}
			art={<SystemArt name="Velloran Reach" star="K" planets={[
				{ kind: "metal_rich_body" }, { kind: "high_metal_content_world", label: "2" }, { kind: "earthlike_world", label: "3" }, { kind: "class_iii_gas_giant" },
				{ kind: "gas_giant", label: "5" }, { kind: "icy_body" }, { kind: "rocky_ice_world" },
			]} />}
			strip={<StatStrip><Stat label="Bodies" value="22" note="18 scanned" /><Stat label="Stations" value="4" /><Stat label="Population" value="1.84" unit="million" /><Stat label="First visit" value={undefined} /><Stat label="Last report" value={<Ago time={new Date(now - 5 * day)} />} /></StatStrip>}
			tabs={<Tabs tabs={parts} label="Parts of the system" />} />
		<p>Open part: {part}</p>
		<Banner mark={<Rank career="explorer" rank={8} label="Elite" size="6rem" />} name="Vesper Lane" note="Explorer" facts={[
			["Balance", "640 million Cr"], ["Where", <SystemName key="where" name="Velloran Reach" address="7207301546731" />], ["Ship", "Anaconda “Long Way Round”"], ["Squadron", null], ["Last journal", <Ago key="when" time={new Date(now - .1 * day)} />],
		]} />
		<Tabs tabs={sections} label="Parts of the commander" name="section" look="buttons" />
		<p>Open section: {section}</p>
		<Grid>
			<Tile to="/" title="Search" icon="search">Markets, stations, systems, bodies and materials near you.</Tile>
			<Tile to="/" title="Market" icon="coins"><strong>61,005 Cr</strong> for gold, 12 ly away.</Tile>
			<Tile to="/" title="Travel" icon="route">38 jumps this week, 1,204 ly in all.</Tile>
		</Grid>
		<Panel title="Stations that buy gold" note="Within 40 ly of Velloran Reach." actions={<Badge tone="ok" icon="check">4 found</Badge>}>
			<Table label="Stations that buy gold" columns={columns} rows={ports} rowKey={port => port.name} sort={["ly"]} />
		</Panel>
		<Grid min="28rem">
			<Panel title="Prices" note="Average of all stations, in credits."><LineChart label="Prices of three metals" series={prices} /></Panel>
			<Panel title="Balance" note="Credits at the end of each day."><LineChart label="Balance" series={wealth} area zero /></Panel>
		</Grid>
		<Panel title="Influence of the factions" note="Percent, over the last 30 days."><LineChart label="Influence of the factions" series={influence} format={percent} steps zero height={340} /></Panel>
		<Grid min="22rem">
			<Panel title="A single value"><LineChart label="Visits" series={single} height={180} /></Panel>
			<Panel title="More lines than colors"><LineChart label="Many lines" series={many} height={180} /></Panel>
			<Panel title="Without values"><LineChart label="Nothing yet" series={[]} height={180} /></Panel>
		</Grid>
		<Grid min="17rem">
			<Panel look="solid" title="Core internal"><Slots>{[
				<Slot key="1" size="8" title="7B Power plant" aside="64 t" facts={[["Power", "27.5 MW"], ["Integrity", 150]]} note="Armored, grade 3" />,
				<Slot key="2" size="7" title="6C Thrusters" aside="32 t" facts={[["Optimal mass", null]]} />,
			]}</Slots></Panel>
			<Panel look="solid" title="Hardpoints"><Slots>{[
				<Slot key="1" size="L" sizeLabel="Large" title="3C Beam laser, gimballed" aside="8 t" facts={[["Power", "2.4 MW"]]} />, <Slot key="2" size="M" sizeLabel="Medium" />, <Slot key="3" size="M" sizeLabel="Medium" note="mining tools only" />,
			]}</Slots></Panel>
			<Panel look="blue" title="Shield"><Facts facts={[["Strength", "640 MJ"], ["Recharge", "4 min 5 s"], ["Recovery", null]]} /></Panel>
		</Grid>
		<Verdict tone="ok" title="Every sample is stored" note="The answer that a page gives first. At most one on a page." />
		<Panel title="Choices" note="More than one can be on."><Grid min="14rem">
			<Choice label="Small" checked={choices.has("small")} onChange={() => setChoices(toggled(choices, "small"))}>12 samples</Choice>
			<Choice label="Large" checked={choices.has("large")} onChange={() => setChoices(toggled(choices, "large"))}>900 samples</Choice>
			<Choice label="Everything" checked={false} disabled onChange={() => {}}>Stored already</Choice>
		</Grid></Panel>
		<Panel title="Services"><div style={{ display: "flex", flexWrap: "wrap", gap: ".5rem" }}><Has icon="store">Market</Has><Has icon="wrench">Outfitting</Has><Has icon="ship" off>Shipyard</Has><Has icon="dna">Vista Genomics</Has><Has off>Black market</Has></div></Panel>
		<Panel title="Medals"><Row min="9rem" align="start">
			<Medal icon="telescope" name="Cartographer" tier={3} count="380 of 1,000 systems" progress={.38} /><Medal icon="dna" name="Botanist" tier={1} count="43 of 100 species" progress={.43} />
			<Medal icon="coins" name="Trader" tier={2} count="6,210 of 10,000 t" progress={.62} /><Medal icon="route" name="Wayfarer" tier={4} count="Every tier earned" /><Medal icon="trophy" name="Racer" tier={0} count="0 of 10 races" progress={0} />
		</Row></Panel>
		<Grid min="22rem">
			<Panel title="Progress">
				<div style={{ display: "flex", flexWrap: "wrap", gap: "1rem", marginBottom: "1.25rem" }}>
					<Ring label="Combat rank" value={41} /><Ring label="Hull" value={92} tone="ok" /><Ring label="Exploration" value={100} tone="info"><strong>Elite</strong><small>done</small></Ring><Ring label="CQC rank" value={null} />
				</div>
				<div style={{ display: "grid", gap: "1rem" }}><Meter label="Cargo" value={118} max={256} text="118 of 256 t" /><Meter label="Fuel" value={14} max={100} tone="danger" /><Meter label="Tritium" value={null} /><Scale label="Empire" value={64} text="Friendly · +64" /><Scale label="Federation" value={-38} text="Unfriendly · -38" /></div>
			</Panel>
			<Panel title="Materials">
				<div style={{ display: "grid", gap: ".6rem" }}>{([["Carbon", 1, 212, 300], ["Vanadium", 2, 61, 250], ["Selenium", 4, 150, 150], ["Polonium", 4, 0, 150], ["Core Dynamics Composites", 5, null, 100]] as const).map(([name, grade, count, max]) =>
					<div key={name} style={{ display: "flex", alignItems: "center", gap: ".7rem" }}><MaterialGrade grade={grade} /><span style={{ flex: 1 }}>{name}</span><FillBox label={name} value={count} max={max} /></div>)}</div>
			</Panel>
			<Panel title="Facts"><Facts facts={[["Allegiance", "Alliance"], ["Government", "Cooperative"], ["Economy", "Refinery"], ["Security", null], ["Bodies", 0]]} /></Panel>
		</Grid>
		<Panel title="Search">
			<div style={{ display: "grid", gap: "1.25rem" }}>
				<Chips label="Quick searches"><ChipLink to="/">Sell gold</ChipLink><ChipLink to="/">Interstellar factors</ChipLink><ChipLink to="/">Material traders</ChipLink></Chips>
				<Grid min="14rem">
					<Field label="Commodity" hint="Type a few letters."><input type="text" defaultValue="Gold" /></Field>
					<Field label="Near" problem="No system has this name."><input type="text" defaultValue="Vellora Raech" /></Field>
					<Field label="Landing pad"><select><option>Large</option><option>Any</option></select></Field>
				</Grid>
				<Segments label="Look for" name="aim" options={[["footfall", "No footfall", "flag"], ["value", "High value", "coins"], ["life", "Life", "dna"]]} value={aim} onChange={setAim} />
				<Choices choices={spans} label="Time to show" name="days" />
				<Chips label="I want to">{["buy", "sell"].map(value => <Chip key={value} pressed={side === value} onClick={() => setSide(value)}>{value}</Chip>)}</Chips>
				<div style={{ display: "flex", flexWrap: "wrap", gap: ".6rem" }}><Button look="primary" icon="search">Search</Button><ButtonLink to="/" icon="map-pin">A link</ButtonLink><Button disabled>Not now</Button><Button icon="x" aria-label="Clear" /><CopyButton text="Velloran Reach" />
					<Menu icon="sliders-horizontal" label="A menu"><MenuItem icon="info" note="What it does." onClick={() => {}}>A choice</MenuItem></Menu></div>
			</div>
		</Panel>
		<Grid min="22rem">
			<Panel title="States"><div style={{ display: "grid", gap: ".8rem" }}>
				<Notice>New data arrives every few minutes.</Notice><Notice tone="ok">Imported 1.2 million systems.</Notice><Notice tone="warn">The last report is three days old.</Notice>
				<ErrorNotice retry={() => {}}>The market could not be loaded.</ErrorNotice>
				<div style={{ display: "flex", flexWrap: "wrap", gap: ".5rem" }}><Badge>Quiet</Badge><Badge tone="accent">Accent</Badge><Badge tone="ok" icon="check">Good</Badge><Badge tone="warn" icon="warning">Old</Badge><Badge tone="danger" icon="x">Failed</Badge><Badge tone="info">Info</Badge></div>
			</div></Panel>
			<Panel title="Loading"><Loading lines={6} /></Panel>
			<Panel title="Empty"><Empty title="No ships yet" icon="rocket" action={<Button>How to connect</Button>}>Your ships appear after the collector has read a journal.</Empty></Panel>
		</Grid>
		<Panel title="Materials: grades and kinds" note="Each grade adds something to the shape, so nobody needs the color.">
			<Row>
				{([1, 2, 3, 4, 5] as Grade[]).map(grade => <Sheet key={grade} label={`${grade} · ${materialGrades[grade - 1]}`}><MaterialGrade grade={grade} size="4rem" /><span style={{ display: "flex", gap: ".6rem", alignItems: "center" }}><MaterialGrade grade={grade} size="24" /><MaterialGrade grade={grade} size="16" /></span></Sheet>)}
				{(Object.keys(materialKinds) as Kind[]).map(kind => <Sheet key={kind} label={materialKinds[kind]}><MaterialKind kind={kind} size="4rem" /><span style={{ display: "flex", gap: ".6rem", alignItems: "center" }}><MaterialKind kind={kind} size="24" /><MaterialKind kind={kind} size="16" /></span></Sheet>)}
			</Row>
			<p style={{ marginTop: "1rem", color: "var(--soft)", filter: "grayscale(1)" }}>Without color: {([1, 2, 3, 4, 5] as Grade[]).map(grade => <span key={grade} style={{ marginInlineEnd: ".6rem" }}><MaterialGrade grade={grade} size="20" /></span>)}</p>
		</Panel>
		<Panel title="Ranks" note="Each career has a shape and a color. Each rank lights one more part of the ring, and the last one gives it rays.">
			<Row min="8rem">
				{(Object.keys(careers) as Career[]).map((career, index) => <Sheet key={career} label={careers[career]}><Rank career={career} rank={[8, 4, 13, 2, 7, 3, 9, 14][index]} label="Example" size="6rem" /></Sheet>)}
			</Row>
			<h3 style={{ margin: "1.5rem 0 .75rem" }}>Every rank of one career</h3>
			<Row min="4.5rem" align="start">
				{pilots.map((name, rank) => <Sheet key={name} label={name}><Rank career="combat" rank={rank} label={name} size="4rem" /></Sheet>)}
				<Sheet label="Unknown"><Rank career="combat" rank={null} label="Unknown" size="4rem" /></Sheet>
			</Row>
			<h3 style={{ margin: "1.5rem 0 .75rem" }}>Small</h3>
			<div style={{ display: "flex", flexWrap: "wrap", gap: "1rem" }}>{(Object.keys(careers) as Career[]).map(career => <Rank key={career} career={career} rank={5} label="Example" size="2rem" />)}</div>
		</Panel>
		<Panel title="Stars and planets" note="Drawn at any size, with the light from any side.">
			<Row min="7.5rem" align="start">
				{(Object.keys(starColors) as StarClass[]).map(type => <Sheet key={type} label={`Class ${type}`}><svg viewBox="-50 -50 100 100" width="90" height="90" aria-hidden="true"><Star type={type} r={18} glow={2.7} /></svg></Sheet>)}
				{Object.keys(planets).map(kind => <Sheet key={kind} label={kind.replaceAll("_", " ")}><svg viewBox="-50 -50 100 100" width="90" height="90" aria-hidden="true"><Planet kind={kind} r={38} /></svg></Sheet>)}
			</Row>
		</Panel>
		<Panel title="Stations" note="An icon and a drawing for each type. A site is drawn as far as it is built.">
			<Row min="9rem" align="start">{stationTypes.map(type => <Sheet key={type} label={type.replaceAll("_", " ")}><span style={{ display: "block", width: "9rem", height: "7rem" }}><StationArt type={type} built={type === "space_construction_depot" ? .6 : 1} /></span><StationIcon type={type} size="1.75rem" /></Sheet>)}</Row>
		</Panel>
		<Panel title="Ships" note="Types that are built alike share a hull. The last one is for a type that nobody has drawn yet.">
			<Row min="10rem" align="start">{[...shipSymbols, "a_new_ship"].map(type => <Sheet key={type} label={shipName(type)}><ShipArt type={type} /></Sheet>)}</Row>
		</Panel>
		<Panel title="General icons" note="From Lucide.">
			<Row min="6.5rem" align="start">{(Object.keys(lucide) as IconName[]).map(name => <Sheet key={name} label={name}><Icon name={name} size="1.75rem" /></Sheet>)}</Row>
		</Panel>
	</main>;
}

const router = createRouter({ routeTree: createRootRoute({ component: Components, notFoundComponent: () => null }) });
createRoot(document.getElementById("app")!).render(<RouterProvider router={router as never} />);
