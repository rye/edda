import { useMemo, useState, type ReactNode } from "react";
import { materialCount, type CommanderReads, type LockerItem } from "../commander-api";
import { findMaterial, gradeCaps, grades, materialCategories, materialGrid, materials, type Material, type MaterialCategory } from "../names/materials";
import { readableSymbol } from "../names/readable";
import { Ago, Badge, Button, Empty, Field, Grid, Hero, MaterialGrade, MaterialKind, Panel, Ring, Stat, StatStrip, Table, Tabs, useTab, type Column, type Kind } from "../ui";
import { classes } from "../ui/classes";
import styles from "./commander.module.css";
import { Loaded, Trust } from "./parts";
import { useRead } from "./reads";
import { count, plural, sentence } from "./words";

type Inventory = CommanderReads["inventory"];
const views = [{ id: "materials", label: "Materials" }, { id: "cargo", label: "Cargo" }, { id: "locker", label: "Ship locker" }] as const;
const looks = [{ id: "grid", label: "By grade", icon: "layout-grid" }, { id: "list", label: "As a list", icon: "list" }] as const;
const categories = materialCategories.map(category => ({ id: category.toLowerCase(), label: category, category }));
const kinds: Readonly<Record<MaterialCategory, Kind>> = { Raw: "raw", Manufactured: "manufactured", Encoded: "encoded" };

export function Inventory() {
	const view = useTab(views, "view");
	const materials = useRead("inventory"), cargo = useRead("cargo", "", view === "cargo"), locker = useRead("shipLocker", "", view === "locker");
	return <>
		<Hero size="small" seed="inventory" title={view === "materials" ? "Materials" : view === "cargo" ? "Cargo" : "Ship locker"}
			lede={view === "materials" ? "For engineers, synthesis and technology brokers." : view === "cargo" ? cargo.data?.vessel === "SRV" ? "What your SRV carries. The game says nothing about the ship's hold while you drive." : "What is in your ship's hold." : "What you keep for your suits and weapons, without your backpack."}
			strip={view === "materials" && materials.data && <MaterialStats inventory={materials.data} />} tabs={<Tabs tabs={views} label="Materials" name="view" />} />
		{view === "materials" ? <Materials read={materials} /> : view === "cargo" ? <Cargo read={cargo} /> : <Locker read={locker} />}
	</>;
}

interface Held { material: Material; held: number | null }
/** Every material with its count, and those that only the journal knows. */
function allHeld(inventory: Inventory) {
	const known = materials.map((material): Held => ({ material, held: materialCount(inventory, material) }));
	const others = materialCategories.flatMap(category => Object.entries(inventory.materials[category] ?? {}).filter(([symbol]) => !findMaterial(symbol))
		.map(([symbol, held]): Held => ({ material: { symbol, name: readableSymbol(symbol), category, group: "Other", grade: null, cap: null }, held: Number(held) })));
	return [...known, ...others];
}
const isFull = ({ material, held }: Held) => material.cap !== null && held !== null && held >= material.cap;

function MaterialStats({ inventory }: { inventory: Inventory }) {
	const all = useMemo(() => allHeld(inventory), [inventory]);
	return <div className={styles.kinds}><StatStrip>{materialCategories.map(category => {
		const list = all.filter(({ material }) => material.category === category), known = list.filter(({ held }) => held !== null);
		const sum = known.reduce((total, { held }) => total + held!, 0), room = list.reduce((total, { material }) => total + (material.cap ?? 0), 0);
		const full = list.filter(isFull).length;
		return <div key={category} className={styles.kind}>
			<Ring label={category} value={known.length ? sum : null} max={room} size="4.5rem"><MaterialKind kind={kinds[category]} label={null} size="2rem" /></Ring>
			<Stat label={category} value={known.length ? count(sum) : null} note={known.length ? full ? `${full} full` : "none full" : undefined} />
		</div>;
	})}</StatStrip></div>;
}

function Materials({ read }: { read: ReturnType<typeof useRead<"inventory">> }) {
	const look = useTab(looks, "look"), kind = useTab(categories, "kind");
	const [find, setFind] = useState("");
	const query = find.trim().toLowerCase();
	const all = useMemo(() => read.data ? allHeld(read.data) : [], [read.data]);
	const found = useMemo(() => all.filter(({ material }) => material.name.toLowerCase().includes(query)), [all, query]);
	const empty = read.data && all.every(({ held }) => held === null);
	return <>
		<Trust of={{ "your materials": read }} />
		<Loaded read={read} lines={12}>{() => empty ? <Empty title="No materials yet" icon="gem">The game lists them when it starts.</Empty> : <>
			<div className={styles.controls}>
				<Field label="Find a material" hint={query ? `${found.length} of ${plural(all.length, "material")} match` : `${plural(all.length, "material")}`}>
					<input type="search" value={find} onChange={event => setFind(event.target.value)} /></Field>
				<div className={styles.looks}><Tabs tabs={looks} label="Look" name="look" look="buttons" /></div>
			</div>
			{!found.length ? <Empty title={`No material is called “${find.trim()}”`} icon="search" action={<Button onClick={() => setFind("")}>Show all</Button>}>Try a part of its name.</Empty>
				: look === "list" ? <Table label="Materials" columns={columns} rows={found} rowKey={({ material }) => `${material.category} ${material.symbol}`} sort={["name"]} limit={200} />
				: <>
					{!query && <Tabs tabs={categories} label="Kind of material" name="kind" look="buttons" />}
					{/* A search looks through all kinds. */}
					{categories.filter(({ id }) => query || id === kind).map(({ category }) => <GradeGrid key={category} category={category} found={found.filter(({ material }) => material.category === category)} all={!query} />)}
				</>}
		</>}</Loaded>
	</>;
}

const columns: readonly Column<Held>[] = [
	{ id: "name", label: "Material", value: ({ material }) => material.name },
	{ id: "held", label: "You have", value: ({ held }) => held, cell: ({ held }) => count(held), end: true, descending: true },
	{ id: "room", label: "Full", value: ({ material, held }) => material.cap && held !== null ? held / material.cap : null, descending: true, cell: ({ material, held }) => material.cap ? <Amount held={held} cap={material.cap} /> : null },
	{ id: "grade", label: "Grade", value: ({ material }) => material.grade, cell: ({ material }) => material.grade && <span className={styles.withIcon}><MaterialGrade grade={material.grade} label={null} size="1.4rem" />{material.grade}</span> },
	{ id: "group", label: "Trader group", value: ({ material }) => groupName(material.group) },
	{ id: "kind", label: "Kind", value: ({ material }) => material.category, cell: ({ material }) => <span className={styles.withIcon}><MaterialKind kind={kinds[material.category]} label={null} size="1.4rem" />{material.category}</span> },
];
const Amount = ({ held, cap }: { held: number | null; cap: number }) => <span className={styles.amount} role="img" aria-label={held === null ? "Unknown" : `${Math.round(held / cap * 100)}%`}>
	{held !== null && <i style={{ width: `${Math.min(1, held / cap) * 100}%` }} />}</span>;

function Cell({ material, held }: Held) {
	const full = isFull({ material, held });
	return <div className={classes(styles.material, !held && styles.without, full && styles.full)}>
		{material.grade && <MaterialGrade grade={material.grade} size="1.6rem" />}
		<span className={styles.materialName}>{material.name}</span>
		<span className={styles.held}>{held === null ? "Unknown" : <><b>{count(held)}</b>{material.cap !== null && <small> / {material.cap}</small>}</>}{full && <Badge tone="accent">Full</Badge>}</span>
		{material.cap !== null ? <Amount held={held} cap={material.cap} /> : <span className={styles.amount} hidden />}
	</div>;
}

const groupName = (group: string) => group.replace(/^Category (?=\d)/, "Group ");

/** The groups of a material trader as rows with a column for each grade, then what no trader takes. */
function GradeGrid({ category, found, all }: { category: MaterialCategory; found: readonly Held[]; all: boolean }) {
	if (!found.length) return null;
	const bySymbol = new Map(found.map(held => [held.material.symbol, held]));
	const groups = materialGrid(category);
	const traded = groups.filter(({ group }) => group !== "Guardian" && group !== "Thargoid");
	const last = category === "Raw" ? 4 : 5;
	const rows = traded.map(({ group }) => ({ group, cells: grades.slice(0, last).map(grade => found.find(({ material }) => material.group === group && material.grade === grade)) })).filter(({ cells }) => cells.some(Boolean));
	const others = ["Guardian", "Thargoid", "Other"].map(group => ({ group, list: [...bySymbol.values()].filter(({ material }) => material.group === group) })).filter(({ list }) => list.length);
	return <Panel title={<span className={styles.withIcon}><MaterialKind kind={kinds[category]} label={null} size="1.6rem" />{category}</span>} note={all ? "In the groups of a material trader." : `${plural(found.length, "match", "matches")}`}>
		{rows.length > 0 && <div className={classes(styles.byGrade, !all && styles.matches)} data-grades={last}>
			{all && <div className={styles.gradeHead} aria-hidden="true"><span />{grades.slice(0, last).map(grade => <span key={grade}><MaterialGrade grade={grade} label={null} size="1.7rem" />Grade {grade}<small>holds {gradeCaps[grade]}</small></span>)}</div>}
			{rows.map(({ group, cells }) => <section key={group} aria-label={group}><h3>{groupName(group)}</h3>
				{cells.map((held, index) => held ? <Cell key={held.material.symbol} {...held} /> : all && <span key={index} className={styles.none} />)}</section>)}
		</div>}
		{others.map(({ group, list }) => <OtherGroup key={group} group={group} list={list} all={all} />)}
	</Panel>;
}

/** Most commanders have few of these, so the ones that they lack wait behind a button. */
function OtherGroup({ group, list, all }: { group: string; list: readonly Held[]; all: boolean }) {
	const [open, setOpen] = useState(false);
	const have = list.filter(({ held }) => held), shown = all && !open ? have : list;
	return <section className={styles.others} aria-label={group}>
		<h3>{group}{all && have.length < list.length && <Button look="quiet" aria-expanded={open} onClick={() => setOpen(!open)}>{open ? "Only what you have" : `Show all ${list.length}`}</Button>}</h3>
		{shown.length ? <div className={styles.flow}>{shown.map(held => <Cell key={held.material.symbol} {...held} />)}</div> : <p className={styles.quiet}>{list.some(({ held }) => held === null) ? "The game has not said yet if you have any of these." : "You have none of these."}</p>}
	</section>;
}

type CargoItem = NonNullable<CommanderReads["cargo"]["items"]>[number];
const cargoColumns: readonly Column<CargoItem>[] = [
	{ id: "name", label: "Commodity", value: row => row.name ?? readableSymbol(row.symbol) },
	{ id: "count", label: "Tons", value: row => Number(row.count), cell: row => count(row.count), end: true, descending: true },
	{ id: "category", label: "Category", value: row => row.category },
	{ id: "about", label: "About it", cell: row => <span className={styles.withIcon}>{row.mission_id && <Badge tone="info" icon="flag">For a mission</Badge>}{Number(row.stolen) > 0 && <Badge tone="danger">{count(row.stolen)} stolen</Badge>}{!row.mission_id && !Number(row.stolen) && "–"}</span> },
];
const Written = ({ file }: { file: CommanderReads["cargo"]["file"] }) => file.written_at ? <p className={styles.quiet}>Written by the game <Ago time={file.written_at} />.</p> : null;

function Cargo({ read }: { read: ReturnType<typeof useRead<"cargo">> }) {
	return <>
		<Trust of={{ "your cargo": read }} dated />
		<Loaded read={read} lines={6}>{({ items, total_count, file, unreadable_rows }) => items === null ? <Unread file={file} what="cargo" /> : <>
			{items.length > 0 && <Panel title={`${count(total_count) ?? "Unknown"} t on board`}><Table label="Cargo" columns={cargoColumns} rows={items} rowKey={row => `${row.symbol} ${row.mission_id}`} sort={["count", true]} /></Panel>}
			{!items.length && (Number(unreadable_rows) > 0 ? <Empty title="What is in the hold could not be read" icon="warning" /> : <Empty title="The hold is empty" icon="package" />)}
			{Number(unreadable_rows) > 0 && <p className={styles.quiet}>{plural(unreadable_rows, "row")} of the list could not be read{items.length > 0 && ", so more is on board"}.</p>}
			<Written file={file} />
		</>}</Loaded>
	</>;
}
const Unread = ({ file, what }: { file: CommanderReads["cargo"]["file"]; what: string }) => file.status === "unreadable"
	? <Empty title={`The game's list of your ${what} could not be read`} icon="warning">The next one replaces it.</Empty> : <Empty title={`No ${what} yet`} icon="package">The game writes the list while you play.</Empty>;

const lockerNames = { items: "Goods", components: "Assets", data: "Data", consumables: "Consumables" } as const;
function Locker({ read }: { read: ReturnType<typeof useRead<"shipLocker">> }) {
	const [find, setFind] = useState("");
	const query = find.trim().toLowerCase();
	const name = (row: LockerItem) => row.name ?? readableSymbol(row.symbol);
	return <>
		<Trust of={{ "your ship locker": read }} dated />
		<Loaded read={read} lines={8}>{({ categories, file, unreadable_rows }) => Object.values(categories).every(rows => rows === null) ? <Unread file={file} what="ship locker" /> : <>
			<div className={styles.find}><Field label="Find something" hint={query ? `${Object.values(categories).flatMap(rows => rows ?? []).filter(row => name(row).toLowerCase().includes(query)).length} match` : undefined}><input type="search" value={find} onChange={event => setFind(event.target.value)} /></Field></div>
			<Grid min="19rem">{(Object.keys(lockerNames) as (keyof typeof lockerNames)[]).map(id => {
				const rows = categories[id], shown = rows?.filter(row => name(row).toLowerCase().includes(query)).sort((a, b) => name(a).localeCompare(name(b)));
				return <Panel key={id} title={lockerNames[id]} note={rows ? plural(rows.reduce((sum, row) => sum + Number(row.count), 0), "item") : undefined}>
					{!shown ? <p className={styles.quiet}>Unknown</p> : shown.length ? <ul className={styles.tally}>{shown.map((row, index) => <li key={`${row.symbol} ${index}`}><span>{sentence(name(row))}{row.mission_id && <> <Badge tone="info">For a mission</Badge></>}</span><b>{count(row.count)}</b></li>)}</ul>
						: <p className={styles.quiet}>{rows!.length ? "No match" : "Empty"}</p>}
				</Panel>;
			})}</Grid>
			{Number(unreadable_rows) > 0 && <p className={styles.quiet}>{plural(unreadable_rows, "row")} of the list could not be read, so you have more than this.</p>}
			<Written file={file} />
		</>}</Loaded>
	</>;
}
