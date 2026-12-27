/** What to bring, with who makes it and the nearest place that sells it. */
import { Link } from "@tanstack/react-router";
import { useMemo, useState } from "react";
import { economyNames } from "../../colony/buildings";
import { goodOf, tonnes, trips, type Need } from "../../colony/materials";
import { listText } from "../../colony/overview";
import { stationName } from "../../places/names";
import { isBusy } from "../../private-reads";
import { Ago, Button, CopyButton, Empty, Field, Stat, Table, type Column } from "../../ui";
import styles from "./colonies.module.css";
import { about, sellerRadius, tons, useSeller, useShip } from "./data";

function Seller({ address, need, room }: { address: string; need: Need; room?: number }) {
	// The name can be in the language of the player's game, which the search doesn't know.
	const seller = useSeller(address, need.id, Math.min(need.tonnes, room ?? 100));
	if (seller.isPending) return <span className={styles.quiet} role="status">Looking…</span>;
	if (seller.error && !seller.data) return <span className={styles.quiet}>{isBusy(seller.error) ? "Search is busy." : "Could not look."} <Button look="quiet" onClick={() => void seller.refetch()}>Try again<span className="visually-hidden"> for {need.name}</span></Button></span>;
	const found = seller.data;
	if (!found) return <span className={styles.quiet}>Nobody reported one within {sellerRadius} ly</span>;
	return <span className={styles.seller}>
		<Link to="/station/$id" params={{ id: found.id }}>{stationName(found)}</Link>
		<small>{found.system?.name && `${found.system.name}, `}{found.distance_ly ? `${found.distance_ly.toLocaleString("en", { maximumFractionDigits: 1 })} ly` : "in this system"}{found.supply != null && `, ${tons(found.supply)} in stock`}{found.market_at && <> <Ago time={found.market_at} /></>}</small>
	</span>;
}

/** Which economy sells it, for somebody who looks for a market. */
function madeBy(id: string) {
	const good = goodOf(id);
	if (good && good.from.length > 4) return "Most economies";
	return good && good.from.map(({ economy, only }) => `${economyNames[economy]}${only === "surface" ? " on the ground" : only === "orbit" ? " in orbit" : ""}`).join(" or ");
}

/** `address` is the system that it is brought to. */
export function Needs({ title, needs, address, room }: { title: string; needs: readonly Need[]; address?: string; room?: number }) {
	const [looking, setLooking] = useState(false);
	const columns = useMemo((): Column<Need>[] => [
		{ id: "name", label: "Commodity", value: ({ name }) => name },
		{ id: "tonnes", label: "To bring", end: true, descending: true, value: ({ tonnes }) => tonnes, cell: ({ tonnes }) => <strong className={styles.amount}>{tons(tonnes)}</strong> },
		...room ? [{ id: "trips", label: "Full loads", end: true, descending: true, value: ({ tonnes }: Need) => tonnes / room, cell: ({ tonnes }: Need) => (tonnes / room).toLocaleString("en", { maximumFractionDigits: 1 }) }] : [],
		{ id: "from", label: "Sold by", value: ({ id }) => madeBy(id), wrap: true },
		...address && looking ? [{ id: "seller", label: "Nearest seller", wrap: true, cell: (need: Need) => <Seller address={address} need={need} room={room} /> }] : [],
	], [address, looking, room]);
	return <>
		<div className={styles.tools}>
			{address && !looking && <Button icon="store" onClick={() => setLooking(true)}>Find the nearest sellers</Button>}
			<span className={styles.copy}>Copy as text<CopyButton text={listText(title, needs)} label="Copy the list as text" /></span>
		</div>
		{looking && <p className={styles.quiet}>The nearest market with at least one load in stock, not counting carriers. Stock changes after every report.</p>}
		<Table label={title} columns={columns} rows={needs} rowKey={({ id }) => id} empty={<Empty title="Nothing left to bring" icon="check" />} />
	</>;
}

/** The cargo room to count trips with: that of the ship, or what the player says. */
export function useRoom() {
	const ship = useShip();
	const [said, setSaid] = useState<string>();
	const text = said ?? (ship ? String(ship.room) : "");
	const room = /^\d{1,5}$/.test(text) && Number(text) > 0 ? Number(text) : undefined;
	return { room, field: <Field label="Cargo space" hint={said === undefined && ship ? `Tonnes, from your ${ship.name}.` : "Tonnes that fit in your ship, to count the trips."}>
		<input type="number" inputMode="numeric" min={1} max={99_999} value={text} onChange={({ target }) => setSaid(target.value)} />
	</Field> };
}
export function Load({ needs, room, exact }: { needs: readonly Need[]; room?: number; exact: boolean }) {
	const total = tonnes(needs);
	return <div className={styles.load}><Stat label="To bring" value={exact ? tons(total) : `~${about(total)}`} />
		<Stat label="Trips" value={trips(total, room)?.toLocaleString("en")} note={room ? `With ${tons(room)} each` : undefined} /></div>;
}
