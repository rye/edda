import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { afterEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import {
	Ago, Facts, FillBox, MaterialGrade, Medal, Menu, Meter, planetLook, Rank, Ring, Scale, ShipArt, Slot, starLook, Stat, Table, Tabs, careers, drawnShips, relativeTime, useTab, type Career, type Column, type Grade, type Tab,
} from "../src/next/ui";
import { shipSymbols } from "../src/next/names/ships";
import { LineChart, spread, type Series } from "../src/next/ui/chart";

let cleanUp = () => {};
afterEach(() => cleanUp());

/** Shows a component at an address. */
async function open(component: () => ReactNode, path = "/") {
	const window = new Window({ url: `http://fixture.test${path}` });
	const globals = { window, document: window.document, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {} };
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
	const { createRoot } = await import("react-dom/client");
	const mount = window.document.body.appendChild(window.document.createElement("div")) as unknown as HTMLElement;
	const root: Root = createRoot(mount);
	cleanUp = () => {
		act(() => root.unmount());
		for (const [key, descriptor] of Object.entries(previous)) descriptor ? Object.defineProperty(globalThis, key, descriptor) : Reflect.deleteProperty(globalThis, key);
		cleanUp = () => {};
	};
	const router = createRouter({ routeTree: createRootRoute({ component }), history: createMemoryHistory({ initialEntries: [path] }) });
	await act(async () => root.render(<QueryClientProvider client={new QueryClient()}><RouterProvider router={router as never} /></QueryClientProvider>));
	return { mount, router, click: (element: Element | null) => act(async () => (element as HTMLElement).click()) };
}

const day = 86_400_000;

test("times are relative, with the exact time on hover, and unknown times say so", () => {
	const now = Date.UTC(2026, 0, 31, 12);
	expect([0, -5 * 60_000, -1 * day, -5 * day, -40 * day, 3 * 3_600_000].map(offset => relativeTime(now + offset, now)))
		.toEqual(["just now", "5 minutes ago", "1 day ago", "5 days ago", "1 month ago", "in 3 hours"]);
	const html = renderToStaticMarkup(<Ago time={new Date(Date.now() - 5 * day)} />);
	expect(html).toContain(">5 days ago</time>");
	expect(html).toMatch(/title="[^"]+ UTC"/);
	for (const missing of [null, undefined, "", "0001-01-01T00:00:00Z", "not a time"]) expect(renderToStaticMarkup(<Ago time={missing} />)).toBe("<span>Unknown</span>");
});

test("a missing value is unknown and zero is zero", () => {
	for (const missing of [null, undefined]) {
		expect(renderToStaticMarkup(<Stat label="Bodies" value={missing} />)).toContain("Unknown");
		expect(renderToStaticMarkup(<Facts facts={[["Bodies", missing]]} />)).toContain("Unknown");
		expect(renderToStaticMarkup(<Slot size="4" title="Shield" facts={[["Mass", missing]]} />)).toContain("Unknown");
		for (const part of [<Meter label="Fuel" value={missing} />, <Ring label="Fuel" value={missing} />, <FillBox label="Fuel" value={missing} max={10} />]) {
			const html = renderToStaticMarkup(part);
			expect(html).toContain('role="img" aria-label="Fuel: unknown"');
			expect(html).not.toMatch(/>0%?</);
		}
	}
	expect(renderToStaticMarkup(<Stat label="Bodies" value={0} />)).toContain(">0<");
	expect(renderToStaticMarkup(<Facts facts={[["Bodies", 0]]} />)).toContain("<dd>0</dd>");
	expect(renderToStaticMarkup(<Meter label="Fuel" value={0} />)).toContain('aria-valuenow="0"');
	expect(renderToStaticMarkup(<FillBox label="Iron" value={300} max={300} />)).toContain('aria-valuetext="300 of 300, full"');
});

test("icons for game things have names", () => {
	const names = [
		...([1, 2, 3, 4, 5] as Grade[]).map(grade => <MaterialGrade grade={grade} />),
		...(Object.keys(careers) as Career[]).flatMap(career => [null, 0, 5, 14].map(rank => <Rank career={career} rank={rank} label={`Example ${rank}`} />)),
	].map(icon => renderToStaticMarkup(icon).match(/role="img" aria-label="([^"]+)"/)?.[1]);
	expect(names).not.toContain(undefined);
	expect(new Set(names).size).toBe(names.length);
	expect(renderToStaticMarkup(<MaterialGrade grade={3} label={null} />)).toContain('aria-hidden="true"');
	expect(renderToStaticMarkup(<Medal icon="trophy" name="Racer" tier={0} count="0 of 10 races" />)).toContain('aria-label="Not earned"');
});

interface Port { name: string; price: number | null }
const ports: Port[] = [{ name: "Dock 10", price: 20 }, { name: "Dock 9", price: null }, { name: "Alpha", price: 100 }];
const columns: Column<Port>[] = [
	{ id: "name", label: "Station", value: port => port.name },
	{ id: "price", label: "Price", value: port => port.price, end: true, descending: true },
	{ id: "note", label: "Note", cell: () => "-" },
];

test("a table sorts by number and by name, with missing values last", async () => {
	const { mount, click } = await open(() => <Table label="Ports" columns={columns} rows={ports} rowKey={port => port.name} />);
	const names = () => [...mount.querySelectorAll("tbody th")].map(cell => cell.textContent);
	const header = (label: string) => [...mount.querySelectorAll("thead th")].find(cell => cell.textContent === label)!;
	expect(names()).toEqual(["Dock 10", "Dock 9", "Alpha"]);
	expect(header("Note").querySelector("button")).toBeNull();
	await click(header("Price").querySelector("button"));
	expect(names()).toEqual(["Alpha", "Dock 10", "Dock 9"]);
	expect(header("Price").getAttribute("aria-sort")).toBe("descending");
	await click(header("Price").querySelector("button"));
	expect(names()).toEqual(["Dock 10", "Alpha", "Dock 9"]);
	await click(header("Station").querySelector("button"));
	expect(names()).toEqual(["Alpha", "Dock 9", "Dock 10"]);
	expect(mount.textContent).toContain("Unknown");
});

test("the open tab is in the address, and the first needs none", async () => {
	const tabs: Tab[] = [{ id: "overview", label: "Overview" }, { id: "bodies", label: "Bodies" }];
	const { mount, router, click } = await open(function Parts() {
		return <><Tabs tabs={tabs} label="Parts" /><p>{useTab(tabs)}</p></>;
	}, "/?system=1&tab=bodies");
	const state = () => [mount.querySelector("p")!.textContent, mount.querySelector("[aria-current]")!.textContent, router.state.location.search as unknown];
	expect(state()).toEqual(["bodies", "Bodies", { system: 1, tab: "bodies" }]);
	await click(mount.querySelector("a"));
	expect(state()).toEqual(["overview", "Overview", { system: 1 }]);
	await act(async () => router.navigate({ to: ".", search: { tab: "no such tab" } as never }));
	expect(state().slice(0, 2)).toEqual(["overview", "Overview"]);
});

test("a tab that is a page of its own leaves behind what the address says about the one before", async () => {
	const tabs: Tab[] = [{ id: "ships", label: "Ships" }, { id: "missions", label: "Missions" }];
	const { mount, router, click } = await open(() => <Tabs tabs={tabs} label="Parts" alone />, "/?ship=7");
	await click(mount.querySelectorAll("a")[1]);
	expect(router.state.location.search as unknown).toEqual({ tab: "missions" });
	await click(mount.querySelectorAll("a")[0]);
	expect(router.state.location.search as unknown).toEqual({});
});

test("a menu opens on its button and closes on Escape or a click elsewhere", async () => {
	const { mount, click } = await open(() => <><Menu icon="volume-2" label="Voice" state="off">Settings</Menu><p>Elsewhere</p></>);
	const button = mount.querySelector("button")!, panel = mount.querySelector('[role="group"]')!;
	const events = window as unknown as { KeyboardEvent: typeof KeyboardEvent; Event: typeof Event };
	expect([button.getAttribute("aria-expanded"), button.getAttribute("aria-controls"), panel.hasAttribute("hidden")]).toEqual(["false", panel.id, true]);
	await click(button);
	expect([button.getAttribute("aria-expanded"), panel.hasAttribute("hidden")]).toEqual(["true", false]);
	await act(async () => document.dispatchEvent(new events.KeyboardEvent("keydown", { key: "Escape" })));
	expect(panel.hasAttribute("hidden")).toBe(true);
	expect(document.activeElement).toBe(button);
	await click(button);
	await act(async () => { mount.querySelector("p")!.dispatchEvent(new events.Event("pointerdown", { bubbles: true })); });
	expect(panel.hasAttribute("hidden")).toBe(true);
});

test("a scale goes both ways from its middle, and an unknown value has no bar", () => {
	const bar = (value: number | null) => renderToStaticMarkup(<Scale label="Empire" value={value} />);
	expect(bar(-40)).toContain('aria-valuenow="-40"');
	expect(bar(-40)).not.toBe(bar(40));
	expect(bar(null)).toContain('aria-label="Empire: unknown"');
});

test("every ship has a drawing, and one that nobody knows gets a plain one", () => {
	const drawing = (type: string) => renderToStaticMarkup(<ShipArt type={type} />);
	expect(shipSymbols.filter(symbol => !drawnShips.includes(symbol))).toEqual([]);
	expect(drawing("a_ship_of_tomorrow")).toContain("<path");
	expect(new Set(["sidewinder", "type9", "anaconda", "mandalay"].map(drawing)).size).toBe(4);
});

test("planets and stars look like what they are, by the names of the journal and of the map", () => {
	for (const [journal, map] of [["Earthlike body", "earth_like"], ["Water world", "water_world"], ["High metal content body", "high_metal_content"], ["Icy body", "icy"], ["Sudarsky class III gas giant", "gas_giant_class_3"]]) {
		expect(planetLook(journal), journal).toBe(planetLook(map));
	}
	expect(new Set(["Earthlike body", "Icy body", "Sudarsky class III gas giant"].map(planetLook)).size).toBe(3);
	expect(starLook("M")).not.toBe(starLook("B"));
	expect([planetLook(null), starLook(undefined)]).not.toContain(undefined);
});

test("tags at the ends of lines never cover each other", () => {
	const tags = (...ys: number[]) => ys.map((y, index) => ({ id: String(index), y, text: "" }));
	const places = (ys: number[], bottom: number) => spread(tags(...ys), bottom).map(({ id, y }) => [id, y]);
	expect(places([100, 10], 300)).toEqual([["1", 10], ["0", 100]]);
	expect(places([100, 101, 102], 300)).toEqual([["0", 100], ["1", 122], ["2", 144]]);
	expect(places([295, 296], 300)).toEqual([["0", 278], ["1", 300]]);
});

test("a line chart has a legend that hides lines, a table of its values, and no inline style", async () => {
	const series: Series[] = ["Red", "Blue"].map((label, index) => ({ id: label, label, color: index + 1, points: [[0, index], [day, null], [2 * day, 5 + index]] }));
	const { mount, click } = await open(() => <LineChart label="Shares" series={series} />);
	const legend = () => [...mount.querySelectorAll('[role="group"] button')].map(button => [button.textContent, button.getAttribute("aria-pressed")]);
	expect(legend()).toEqual([["Red", "true"], ["Blue", "true"]]);
	await click(mount.querySelector('[role="group"] button'));
	expect(legend()).toEqual([["Red", "false"], ["Blue", "true"]]);
	expect([...mount.querySelectorAll("svg")].filter(svg => svg.hasAttribute("style"))).toEqual([]);
	const table = mount.querySelector("details")!;
	await act(async () => {
		table.open = true;
		table.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("toggle"));
	});
	expect([...table.querySelectorAll("tbody tr")].map(row => [...row.querySelectorAll("td")].map(cell => cell.textContent))).toEqual([["5", "6"], ["Unknown", "Unknown"], ["0", "1"]]);
});
