import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, createRootRoute, createRouter, RouterProvider } from "@tanstack/react-router";
import { afterEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act, type ReactNode } from "react";
import type { Root } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import {
	Ago, Choices, Facts, FillBox, MaterialGrade, Medal, Menu, Meter, Rank, Ring, Scale, Segments, ShipArt, Slot, Star, Stat, StationArt, StationIcon, Table, Tabs, careers,
	relativeTime, starClass, useChoice, useTab,
	type Career, type Column, type Grade, type Option, type Segment, type Tab,
} from "../src/next/ui";
import { Planet, SystemArt } from "../src/next/ui/system-art";
import { classKey, planets } from "../src/next/orrery/looks";
import { LineChart, spread, valueAt, type Series } from "../src/next/ui/chart";
import { shipSymbols } from "../src/next/names/ships";
import { drawnShips } from "../src/next/ui/ship-art";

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

test("results of arithmetic with something missing are unknown too", () => {
	expect(renderToStaticMarkup(<Stat label="Share" value={NaN} />)).toContain("Unknown");
	expect(renderToStaticMarkup(<Stat label="Name" value="" />)).toContain("Unknown");
	expect(renderToStaticMarkup(<Facts facts={[["Share", NaN]]} />)).toContain("Unknown");
	for (const part of [<Meter label="Fuel" value={NaN} />, <Meter label="Fuel" value={3} max={NaN} />, <Ring label="Fuel" value={0} max={0} />]) {
		expect(renderToStaticMarkup(part)).not.toContain("NaN");
		expect(renderToStaticMarkup(part)).toContain("Fuel: unknown");
	}
	expect(renderToStaticMarkup(<FillBox label="Iron" value={5} max={0} />)).toMatch(/aria-label="Iron: 5".*>5</);
});

test("every body class in the galaxy vocabulary has a look, and a new one does not break the page", async () => {
	const lists = await Bun.file(`${import.meta.dir}/../../../edd-galaxy-model/src/vocabulary/lists.rs`).text();
	const bodies = lists.slice(lists.indexOf('"metal_rich"'), lists.indexOf('"helium_gas_giant"') + 20);
	const names = [...bodies.matchAll(/"([^"]+)"/g)].map(match => match[1]);
	expect(names.length).toBeGreaterThan(30);
	expect(names.filter(name => !(classKey(name) in planets))).toEqual([]);
	for (const [name, key] of [["Earth-like world", "earth_like"], ["Class I gas giant", "gas_giant_class_1"], ["Class IV gas giant", "gas_giant_class_4"], ["Sudarsky class V gas giant", "gas_giant_class_5"],
		["Gas giant with water based life", "gas_giant_with_water_life"], ["Water giant", "water_giant"], ["Helium gas giant", "helium_gas_giant"], ["Rocky ice body", "rocky_ice"], ["High metal content body", "high_metal_content"]] as const) {
		expect([name, classKey(name)]).toEqual([name, key]);
		expect(planets).toHaveProperty(key);
	}
	for (const kind of ["something new", null, undefined]) expect(renderToStaticMarkup(<svg><Planet kind={kind} r={20} /></svg>)).toContain("<circle");
	expect(["K_giant", "B_supergiant", "DAB", "WNC", "CHd", "MS", "S", "TTS", "AeBe", "neutron_star", "N", "black_hole", "supermassive_black_hole", "nebula", "exotic", null].map(starClass))
		.toEqual(["K", "B", "D", "W", "C", "S", "S", "K", "A", "N", "N", "H", "H", "G", "G", "G"]);
	expect(renderToStaticMarkup(<svg><Star type="black_hole" r={20} /></svg>)).toContain('fill="#000"');
	expect(renderToStaticMarkup(<SystemArt name="Example" star="exotic" planets={[{ kind: "something new" }, { kind: null }]} />)).not.toContain("undefined");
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

test("cards, which have no header, can be sorted too", async () => {
	const { mount, click } = await open(() => <Table label="Ports" columns={columns} rows={ports} rowKey={port => port.name} />);
	const names = () => [...mount.querySelectorAll("tbody th")].map(cell => cell.textContent);
	const select = mount.querySelector("select")!;
	expect([...select.options].map(option => option.textContent)).toEqual(["Choose…", "Station", "Price"]);
	await act(async () => {
		select.value = "price";
		select.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("change", { bubbles: true }));
	});
	expect(names()).toEqual(["Alpha", "Dock 10", "Dock 9"]);
	const reverse = [...mount.querySelectorAll("button")].find(button => button.textContent === "Descending")!;
	await click(reverse);
	expect(reverse.textContent).toBe("Ascending");
	expect(names()).toEqual(["Dock 10", "Alpha", "Dock 9"]);
	const css = await Bun.file(`${import.meta.dir}/../src/next/ui/table.module.css`).text();
	expect(css).toContain(".cards thead { display: none; }");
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
	const { mount, click } = await open(() => <><Menu icon="volume-2" label="Voice">Settings</Menu><p>Elsewhere</p></>);
	const button = mount.querySelector("button")!;
	const panel = document.getElementById(button.getAttribute("aria-controls")!)!;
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
	const bar = (value: number | null) => renderToStaticMarkup(<Scale label="Empire" value={value} text={`Reputation ${value}`} />);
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

test("tags at the ends of lines never cover each other", () => {
	const tags = (...ys: number[]) => ys.map((y, index) => ({ id: String(index), y, text: "" }));
	const places = (ys: number[], bottom: number) => spread(tags(...ys), bottom).map(({ id, y }) => [id, y]);
	expect(places([100, 10], 300)).toEqual([["1", 10], ["0", 100]]);
	expect(places([100, 101, 102], 300)).toEqual([["0", 100], ["1", 122], ["2", 144]]);
	expect(places([295, 296], 300)).toEqual([["0", 278], ["1", 300]]);
	// Three tags need 44 pixels between the first and the last.
	expect(places([1, 2, 3], 44)).toHaveLength(3);
	expect(places([1, 2, 3], 43)).toEqual([]);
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

const chart = (points: Series["points"], more: Partial<Series> = {}): Series => ({ id: "one", label: "One", color: 1, points, ...more });
const drawn = (mount: HTMLElement) => mount.querySelector('svg[role="img"], svg[aria-label="Shares"]');
const tags = (mount: HTMLElement) => [...mount.querySelectorAll('span[aria-hidden="true"]')].map(tag => tag.textContent).filter(Boolean);

test("a step holds its value until the next one, and other series tell no sample from unknown", async () => {
	const steady = chart([[0, 40], [2 * day, null], [3 * day, 44]]);
	expect([-1, 0, day, 2 * day, 2.5 * day, 9 * day].map(time => valueAt(steady, time, true))).toEqual([undefined, 40, 40, null, null, 44]);
	expect([0, day, 2 * day, 3 * day].map(time => valueAt(steady, time))).toEqual([40, undefined, null, 44]);
	expect(valueAt(chart([[0, NaN]]), 0)).toBeNull();
	const both = [steady, chart([[0, 60], [day, 55], [3 * day, 50]], { id: "two", label: "Two", color: 2 })];
	for (const [steps, expected] of [[true, [["44", "50"], ["Unknown", "55"], ["40", "55"], ["40", "60"]]], [false, [["44", "50"], ["Unknown", "No sample"], ["No sample", "55"], ["40", "60"]]]] as const) {
		const { mount } = await open(() => <LineChart label="Shares" series={both} steps={steps} />);
		const table = mount.querySelector("details")!;
		await act(async () => {
			table.open = true;
			table.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("toggle"));
		});
		expect([...table.querySelectorAll("tbody tr")].map(row => [...row.querySelectorAll("td")].map(cell => cell.textContent)) as unknown).toEqual(expected);
		cleanUp();
	}
});

test("a chart without values says so instead of drawing an axis", async () => {
	for (const series of [[], [chart([])], [chart([[0, null], [day, null]])]]) {
		const { mount } = await open(() => <LineChart label="Shares" series={series} />);
		expect(mount.textContent).toContain("No values yet");
		expect(drawn(mount)).toBeNull();
		cleanUp();
	}
	const { mount, click } = await open(() => <LineChart label="Shares" series={[chart([[0, 1], [day, 2]]), chart([[0, 3], [day, 4]], { id: "two", label: "Two", color: 2 })]} />);
	expect(drawn(mount)).not.toBeNull();
	for (const button of mount.querySelectorAll('[role="group"] button')) await click(button);
	expect(mount.textContent).toContain("Every line is hidden");
	expect(drawn(mount)).toBeNull();
	await click(mount.querySelector('[role="group"] button'));
	expect(drawn(mount)).not.toBeNull();
});

test("an unknown value is a gap and not zero, a lone value is a dot, and a line that ends unknown has no tag", async () => {
	const lines = (mount: HTMLElement) => [...mount.querySelectorAll("path")].filter(path => path.getAttribute("stroke") === "var(--series-1)").map(path => path.getAttribute("d")!);
	const show = async (points: Series["points"], more?: Partial<Series>) => {
		const { mount } = await open(() => <LineChart label="Shares" series={[chart(points, more)]} />);
		const result = { paths: lines(mount), dots: [...mount.querySelectorAll("svg circle")].filter(dot => dot.getAttribute("fill") === "var(--series-1)").length, tags: tags(mount), html: mount.innerHTML };
		cleanUp();
		return result;
	};
	const gap = await show([[0, 5], [day, 6], [2 * day, null], [3 * day, 7], [4 * day, 6]]);
	// Two pieces, and an axis that never reaches down to zero.
	expect(gap.paths.join(" ").match(/M/g)).toHaveLength(2);
	expect(gap.html).not.toMatch(/>0(?:\.0)?</);
	expect([gap.dots, gap.tags]).toEqual([0, ["6"]]);
	const alone = await show([[0, 5]]);
	expect([alone.dots, alone.tags]).toEqual([1, ["5"]]);
	const isolated = await show([[0, 5], [day, 6], [2 * day, null], [3 * day, 7], [4 * day, null]]);
	expect([isolated.dots, isolated.tags]).toEqual([1, []]);
	expect((await show([[0, 5], [day, 6]], { color: 9 })).html).toContain('stroke-dasharray="7 4"');
	expect((await show([[0, 5], [day, 6]], { color: 9 })).html).not.toContain("--series-9");
});

test("a choice is in the address, except the one that needs none", async () => {
	const choices: Option<number | "all">[] = [{ id: 30, label: "30 days" }, { id: "all", label: "All", count: 7 }];
	const { mount, router, click } = await open(function Parts() {
		return <><Choices choices={choices} label="Time" name="days" initial="all" /><p>{useChoice(choices, "days", "all")}</p></>;
	}, "/?tab=bodies&days=30");
	const state = () => [mount.querySelector("p")!.textContent, [...mount.querySelectorAll("[aria-current]")].map(link => link.textContent), router.state.location.search as unknown];
	expect(state()).toEqual(["30", ["30 days"], { tab: "bodies", days: 30 }]);
	await click(mount.querySelectorAll("a")[1]);
	expect(state()).toEqual(["all", ["All7"], { tab: "bodies" }]);
	await act(async () => router.navigate({ to: ".", search: { days: "no such span" } as never }));
	expect(state().slice(0, 2)).toEqual(["all", ["All7"]]);
});

test("segments are radio buttons with a name, and say what is wrong", async () => {
	const options: Segment[] = [["buy", "Buy", "store"], ["sell", "Sell"]];
	const chosen: string[] = [];
	const { mount, click } = await open(() => <Segments label="I want to" name="side" options={options} value="buy" onChange={value => chosen.push(value)} problem="Choose one." />);
	const buttons = [...mount.querySelectorAll("input")];
	expect(mount.querySelector("legend")!.textContent).toBe("I want to");
	expect(buttons.map(({ type, name, value, checked }) => [type, name, value, checked])).toEqual([["radio", "side", "buy", true], ["radio", "side", "sell", false]]);
	expect(buttons[0].getAttribute("aria-invalid")).toBe("true");
	expect(mount.querySelector(`[id="${mount.querySelector("fieldset")!.getAttribute("aria-describedby")}"]`)!.textContent).toBe("Choose one.");
	await click(buttons[1]);
	expect(chosen).toEqual(["sell"]);
});

test("a table can keep its sort while people are away, and can draw its rows as cards", async () => {
	const names = (mount: HTMLElement) => [...mount.querySelectorAll("li")].map(card => card.textContent);
	const show = (remember: string) => open(() => <Table label="Ports" columns={columns} rows={ports} rowKey={port => port.name} remember={remember} card={port => <b>{port.name}</b>} />);
	const first = await show("one search");
	expect(names(first.mount)).toEqual(["Dock 10", "Dock 9", "Alpha"]);
	const select = first.mount.querySelector("select")!;
	await act(async () => {
		select.value = "price";
		select.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("change", { bubbles: true }));
	});
	expect(names(first.mount)).toEqual(["Alpha", "Dock 10", "Dock 9"]);
	cleanUp();
	expect(names((await show("one search")).mount)).toEqual(["Alpha", "Dock 10", "Dock 9"]);
	cleanUp();
	expect(names((await show("another search")).mount)).toEqual(["Dock 10", "Dock 9", "Alpha"]);
});

test("another part of the page can be the legend of a chart, and what is only assumed has dots", async () => {
	const two = [chart([[0, 1], [day, 2], [2 * day, 2]]), chart([[0, 3], [day, 4], [2 * day, 4]], { id: "two", label: "Two", color: 2 })];
	const strokes = (mount: HTMLElement) => [...mount.querySelectorAll("path")].filter(path => path.getAttribute("stroke")?.startsWith("var(--series"));
	const { mount } = await open(() => <LineChart label="Shares" series={two} until={day} hidden={new Set(["two"])} emphasis="one" />);
	expect(mount.querySelector('[role="group"]')).toBeNull();
	expect(strokes(mount).map(path => [path.getAttribute("stroke"), path.getAttribute("stroke-dasharray")])).toEqual([["var(--series-1)", null], ["var(--series-1)", "1.5 5"]]);
	expect(tags(mount)).toEqual(["2"]);
});

test("every type of station has an icon and a drawing, and an unknown one does not break the page", () => {
	for (const type of ["orbis", "outpost", "fleet_carrier", "settlement", "space_construction_depot", "something new", null]) {
		expect(renderToStaticMarkup(<StationIcon type={type} />)).toMatch(/<(?:path|circle|rect)/);
		expect(renderToStaticMarkup(<StationArt type={type} built={.5} />)).not.toMatch(/NaN|undefined/);
	}
});
