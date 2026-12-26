import { Link } from "@tanstack/react-router";
import { useEffect, useRef } from "react";
import { shipValue, type FittedModule } from "../commander-api";
import { blueprintName, moduleClass, moduleName, mountName } from "../names/modules";
import { shipName } from "../names/ships";
import { Ago, Badge, Empty, Hero, Icon, Panel, ShipArt, Slot, Slots, Stat, StatStrip, type Fact } from "../ui";
import styles from "./commander.module.css";
import { Loaded, PlaceLink, Trust } from "./parts";
import { useRead } from "./reads";
import { count, credits, decimal, percent, place, shipTitle, short } from "./words";

/** The order of the outfitting screen. */
const core = ["Armour", "PowerPlant", "MainEngines", "FrameShiftDrive", "LifeSupport", "PowerDistributor", "Radar", "FuelTank"];
const groups = [
	{ id: "core", title: "Core", kinds: ["core"], look: "solid" }, { id: "optional", title: "Optional", kinds: ["optional", "military"], look: "solid" },
	{ id: "hardpoint", title: "Hardpoints", kinds: ["hardpoint"], look: "solid" }, { id: "utility", title: "Utility mounts", kinds: ["utility"], look: "solid" },
] as const;
const mountSizes = ["", "S", "M", "L", "H"], mountWords = ["", "Small", "Medium", "Large", "Huge"];

/** The larger slots come first, as in the game. */
const order = (a: FittedModule, b: FittedModule) => core.indexOf(a.slot) - core.indexOf(b.slot) || Number(b.slot_size ?? 0) - Number(a.slot_size ?? 0) || a.slot.localeCompare(b.slot, "en", { numeric: true });

function slotSize({ slot, slot_kind, slot_size, module }: FittedModule): [size: string, label: string] {
	const size = Number(slot_size);
	if (slot_kind === "hardpoint") return [mountSizes[size] ?? "?", mountWords[size] ? `${mountWords[size]} hardpoint` : "Hardpoint"];
	if (slot_kind === "utility") return ["U", "Utility mount"];
	if (slot === "Armour") return ["A", "Armor"];
	if (slot_size !== null) return [String(size), `Size ${size} slot`];
	// The game names no size for these slots, so the tab has that of the module.
	return module?.class == null ? ["–", "Size unknown"] : [String(module.class), `Size ${module.class} module`];
}

function Fitted({ row }: { row: FittedModule }) {
	const [size, sizeLabel] = slotSize(row);
	const { engineering, health, on, ammo_in_clip, ammo_in_hopper } = row;
	const facts: Fact[] = [];
	const mount = mountName(row.module);
	if (mount) facts.push(["Mount", mount]);
	if (ammo_in_hopper !== null) facts.push(["Ammo", ammo_in_clip === null ? count(ammo_in_hopper) : `${count(ammo_in_clip)} + ${count(ammo_in_hopper)}`]);
	if (health !== null && Number(health) < 1) facts.push(["Health", percent(health)]);
	const tuned = engineering && [`${blueprintName(engineering.blueprint_name)}${engineering.level === null ? "" : `, grade ${engineering.level}`}`, engineering.experimental_effect_name].filter(Boolean).join(" · ");
	return <Slot size={size} sizeLabel={sizeLabel} title={<>{moduleName(row.module, row.item)}{on === false && <> <Badge>Off</Badge></>}</>} aside={row.slot === "Armour" || !moduleClass(row.module) ? null : <><span className="visually-hidden">Class </span>{moduleClass(row.module)}</>} facts={facts} note={tuned} />;
}

export function Ship({ id, moved }: { id: string; /** Someone just came here from the fleet. */ moved: boolean }) {
	const read = useRead("fittedModules", `&ship_id=${encodeURIComponent(id)}`);
	// The fleet already knows most of it, so that the page does not start empty.
	const fleet = useRead("ships");
	const ship = read.data?.ship ?? fleet.data?.page.rows.find(({ ship_id }) => ship_id === id);
	const title = useRef<HTMLSpanElement>(null);
	const first = useRef(moved);
	useEffect(() => { if (first.current) title.current?.focus({ preventScroll: true }); }, []);
	const loadout = ship?.loadout, value = ship && shipValue(ship);
	const rows = read.data?.page.rows ?? [];
	const type = ship && shipName(ship.ship_type, ship.ship_type_name), where = ship && place(ship.place);
	const unknown = !ship && read.data && fleet.data;
	const changed = loadout?.may_be_outdated && "before you changed a module";
	return <>
		<Hero size="small" seed={ship?.ship_type ?? "hangar"} art={ship && <span className={styles.hangar}><ShipArt type={ship.ship_type} /></span>}
			eyebrow={<Link to="/commander" search={{ tab: "ships" } as never} className={styles.back}><Icon name="chevron-right" />All ships</Link>}
			title={<span ref={title} tabIndex={-1}>{ship ? shipTitle(ship) : unknown ? "No such ship" : "Ship"}</span>}
			lede={ship && <>{[ship.name && type, ship.ident].filter(Boolean).join(" · ")}{(ship.name || ship.ident) && <br />}{ship.active ? "You are flying it" : ship.place.kind === "in_transit" ? "On its way" : "Stored"}{where && <> {ship.place.kind === "in_transit" ? "to" : ship.active ? "in" : "at"} <PlaceLink at={ship.place} /></>}.{ship.possibly_lost && <><br /><Badge tone="warn" icon="warning">May be lost</Badge> You died, and the game has not said yet what became of it.</>}</>}
			strip={ship && <StatStrip>
				<Stat label="Jump range" value={decimal(loadout?.max_jump_range_ly)} unit="ly" note={changed || "at most, as fitted"} />
				<Stat label="Cargo space" value={count(loadout?.cargo_capacity)} unit="t" note={changed} />
				<Stat label="Fuel" value={decimal(loadout?.fuel_capacity_main)} unit="t" />
				<Stat label="Hull" value={percent(loadout?.hull_health)} />
				<Stat label="Value" value={value ? short(value.value) : null} unit="Cr" note={value?.source.sequence === loadout?.source.sequence && changed} />
				<Stat label="Insurance" value={short(loadout?.rebuy)} unit="Cr" note="to replace it" />
			</StatStrip>} />
		<Trust of={{ "the modules": read }} about="this ship and its modules" />
		{unknown ? <Empty title="You don't own this ship" icon="rocket">It may have been sold. The others are in your fleet.</Empty>
			: <Loaded read={read} lines={12}>{() => rows.length ? <>
				<div className={styles.outfit}>{groups.map(({ id, title, kinds, look }) => {
					const slots = rows.filter(({ slot_kind }) => (kinds as readonly string[]).includes(slot_kind)).sort(order);
					return <Panel key={id} title={title} look={look} className={styles[id]}>{slots.length ? <Slots>{slots.map(row => <Fitted key={row.slot} row={row} />)}</Slots> : <p className={styles.quiet}>Nothing fitted.</p>}</Panel>;
				})}</div>
				<p className={styles.quiet}>The game does not list empty slots, so they are not here.{loadout?.changed_since && <> You changed something <Ago time={loadout.changed_since.observed_at} />, after this list.</>}</p>
			</> : <Empty title="Its modules are not known yet" icon="wrench">{credits(value?.value) ? "The game lists them when you board it." : "Board it in the game, and they show up here."}</Empty>}</Loaded>}
	</>;
}
