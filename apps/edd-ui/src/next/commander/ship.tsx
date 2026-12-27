import { Link } from "@tanstack/react-router";
import { useEffect, useRef } from "react";
import { shipValue } from "../commander-api";
import { blueprintName, moduleClass, moduleName, mountName } from "../names/modules";
import { shipName } from "../names/ships";
import { Ago, Badge, Empty, Hero, Icon, Panel, ShipArt, Slot, Slots, Stat, StatStrip, type Fact } from "../ui";
import styles from "./commander.module.css";
import { Loaded, PlaceLink, Trust } from "./parts";
import { useRead } from "./reads";
import { approach, layoutOf, shipSlots, slotsUsed, type ShipSlot, type SlotGroup } from "./ship-slots";
import { count, credits, decimal, percent, place, plural, shipTitle, short } from "./words";

const groups = [
	{ id: "core", title: "Core" }, { id: "optional", title: "Optional" }, { id: "hardpoint", title: "Hardpoints" }, { id: "utility", title: "Utility mounts" },
] as const;
const mountSizes = ["", "S", "M", "L", "H"], mountWords = ["", "Small", "Medium", "Large", "Huge"];

const coreWords: Readonly<Record<string, string>> = { Armour: "armor", PowerPlant: "power plant", MainEngines: "thrusters", FrameShiftDrive: "frame shift drive", LifeSupport: "life support", PowerDistributor: "power distributor", Radar: "sensors", FuelTank: "fuel tank" };

/** What the tab of a slot has, and what that means. */
function slotSize(group: SlotGroup, { name, size, fitted }: ShipSlot): [size: string, label: string] {
	if (group === "hardpoint") return size ? [mountSizes[size]!, `${mountWords[size]} hardpoint`] : ["?", "Hardpoint"];
	if (group === "utility") return ["U", "Utility mount"];
	if (name === "Armour") return ["A", "Armor"];
	if (size !== null) return [String(size), `Size ${size} slot`];
	// Without a layout nothing says how large the slot is, so the tab has the size of the module.
	return fitted?.module?.class == null ? ["–", "Size unknown"] : [String(fitted.module.class), `Size ${fitted.module.class} module`];
}

function ModuleSlot({ group, slot }: { group: SlotGroup; slot: ShipSlot }) {
	const [size, sizeLabel] = slotSize(group, slot), { fitted: row, only } = slot;
	if (!row) return <Slot size={size} sizeLabel={sizeLabel} note={coreWords[slot.name] ?? (only && `${only} only`)} />;
	const { engineering, health, on, ammo_in_clip, ammo_in_hopper } = row;
	const facts: Fact[] = [];
	const mount = mountName(row.module);
	if (mount) facts.push(["Mount", mount]);
	if (ammo_in_hopper !== null) facts.push(["Ammo", ammo_in_clip === null ? count(ammo_in_hopper) : `${count(ammo_in_clip)} + ${count(ammo_in_hopper)}`]);
	const smaller = slot.size && row.module?.class != null && Number(row.module.class) < slot.size && (group === "hardpoint" ? mountWords[slot.size]!.toLowerCase() : `size ${slot.size}`);
	const special = [smaller, only && only !== approach && `${only} only`].filter(Boolean).join(", ");
	if (special) facts.push(["Slot", special]);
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
	const layout = layoutOf(ship?.ship_type ?? ""), slots = shipSlots(layout, rows);
	const partly = groups.filter(({ id }) => !slots[id].complete);
	const type = ship && shipName(ship.ship_type, ship.ship_type_name), where = ship && place(ship.place);
	const unknown = !ship && read.data && fleet.data;
	const changed = loadout?.may_be_outdated && "before you changed a module";
	return <>
		<Hero size="small" seed={ship?.ship_type ?? "hangar"} art={ship && <span className={styles.hangar}><ShipArt type={ship.ship_type} /></span>}
			eyebrow={<Link to="/commander" search={{ tab: "ships" } as never} className={styles.back}><Icon name="chevron-right" />All ships</Link>}
			title={<span ref={title} tabIndex={-1}>{ship ? shipTitle(ship) : unknown ? "No such ship" : "Ship"}</span>}
			lede={ship && <>{[ship.name && type, ship.ident].filter(Boolean).join(" · ")}{(ship.name || ship.ident) && <br />}{ship.active ? "You are flying it" : ship.place.kind === "in_transit" ? "On its way" : "Stored"}{where && <> {ship.place.kind === "in_transit" ? "to" : ship.active ? "in" : "at"} <PlaceLink at={ship.place} /></>}.{layout && <><br /><span className={styles.quiet}>{layout.maker} · {layout.pad} landing pad · {plural(layout.seats, "seat")}</span></>}{ship.possibly_lost && <><br /><Badge tone="warn" icon="warning">May be lost</Badge> You died, and the game has not said yet what became of it.</>}</>}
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
				<div className={styles.outfit}>{groups.map(({ id, title }) => {
					const group = slots[id], [used, all] = slotsUsed(group);
					return <Panel key={id} title={title} look="solid" className={styles[id]} note={group.complete && id !== "core" && `${used} of ${all} used`}>
						{group.slots.length ? <Slots>{group.slots.map(slot => <ModuleSlot key={slot.name} group={id} slot={slot} />)}</Slots> : <p className={styles.quiet}>Nothing fitted.</p>}
					</Panel>;
				})}</div>
				<p className={styles.quiet}>{!layout ? "Only what is fitted is here. The game doesn't list empty slots, and the slots of this type of ship are not known yet."
					: partly.length > 0 && `Empty slots are left out under ${partly.map(({ title }) => title).join(" and ")}, because the game lists other slots there than this type of ship is known to have.`}
				{loadout?.changed_since && <> You changed something <Ago time={loadout.changed_since.observed_at} />, after this list.</>}</p>
			</> : <Empty title="Its modules are not known yet" icon="wrench">{credits(value?.value) ? "The game lists them when you board it." : "Board it in the game, and they show up here."}</Empty>}</Loaded>}
	</>;
}
