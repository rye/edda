import { afterEach, beforeEach, expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import type { Root } from "react-dom/client";
import { WriteTiming } from "../src/next/backend/timing";
import { phaseFamily } from "../src/next/chart-data";
import { feedFixtures } from "./next-fixtures";

const membership = {
	baseline: ["baseline_chunk", "baseline_system", "baseline_maintenance"],
	entity: ["entity_upsert"],
	prepare: ["prepare", "prepare_fallback"],
	transaction: ["chunk_write", "commit", "checkpoint"],
};
const fixture = feedFixtures()["write-timing"];
const template = fixture.phases![0];
const timing = { ...fixture, phases: Object.entries(membership).flatMap(([family, names]) =>
	names.map(phase => ({
		...template, phase, source_kind: phase === "prepare_fallback" ? "eddn" : "import",
		trend: template.trend.map(point => ({
			...point, p50_micros: Number(point.p50_micros) * (family === "baseline" ? 10000 : 1),
		})),
	}))) };

let window: Window;
let root: Root;
let mount: HTMLDivElement;
let previous: Record<string, PropertyDescriptor | undefined>;

beforeEach(async () => {
	window = new Window({ url: "http://fixture.test", settings: { disableJavaScriptEvaluation: true } });
	const settings = { window, document: window.document, DOMPoint: window.DOMPoint, IS_REACT_ACT_ENVIRONMENT: true };
	previous = Object.fromEntries(Object.keys(settings).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(settings)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	const { createRoot } = await import("react-dom/client");
	mount = document.createElement("div");
	document.body.append(mount);
	root = createRoot(mount);
	await render();
});

afterEach(async () => {
	await act(async () => root.unmount());
	for (const [key, descriptor] of Object.entries(previous)) {
		if (descriptor) Object.defineProperty(globalThis, key, descriptor);
		else Reflect.deleteProperty(globalThis, key);
	}
	await window.happyDOM.close();
});

const render = (key = "initial") => act(async () => root.render(<WriteTiming key={key} data={timing} />));
const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector)!;
const plots = () => [...mount.querySelectorAll('[data-metric="latency"]')];
const chart = (family: string) => get<SVGSVGElement>(`svg[aria-label="Write latency: ${family}"]`);
const layout = () => get<HTMLSelectElement>(".controls select");
const click = (label: string) => act(async () => get<HTMLButtonElement>(`button[aria-label="${label}"]`).click());
const change = (select: HTMLSelectElement, value: string) => act(async () => {
	select.value = value;
	select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
});
const showFamilies = async () => {
	await click("All p50 series");
	await change(layout(), "family");
};
const timeAxes = () => plots().filter(plot => [...plot.querySelectorAll("svg text")]
	.some(text => text.textContent.endsWith("UTC"))).map(plot => plot.querySelector("figcaption")?.textContent);

test("latency defaults to Combined and switches to one plot per family", async () => {
	expect(layout().value).toBe("combined");
	expect(plots()).toHaveLength(1);
	await showFamilies();
	expect(plots().map(plot => plot.querySelector("figcaption")?.textContent)).toEqual(Object.keys(membership));
	expect(timeAxes()).toEqual(["transaction"]);
});

test("family membership includes the prepare parent and the EDDN phase", async () => {
	await showFamilies();
	for (const [family, names] of Object.entries(membership)) {
		const labels = [...get(`[aria-label="Write latency: ${family} values"] ul`).querySelectorAll("li")];
		expect(labels.filter(label => label.textContent.includes(" p50 ")).map(label => label.textContent.split(" p50 ")[0]).sort())
			.toEqual(names.map(name => name === "prepare_fallback" ? "eddn · prepare_fallback" : name).sort());
	}
	expect(chart("prepare").querySelectorAll(".source-eddn")).toHaveLength(3);
	expect(get('[aria-label="Latency data table"]').textContent).toContain("baseline_chunkbaseline");
});

test("every Rust write timing phase has the expected family", async () => {
	const rust = await Bun.file(new URL("../../../edda-galaxy/src/write_timing.rs", import.meta.url)).text();
	const names = [...rust.matchAll(/Self::\w+ => "([a-z_]+)"/g)].map(match => match[1]);
	const expected = {
		decode: "transaction", apply: "transaction", chunk_write: "transaction",
		prepare: "prepare", prepare_wait: "prepare", prepare_hit: "prepare", prepare_fallback: "prepare",
		prepare_lookup: "prepare", prepare_payload: "prepare", prepare_chunks: "prepare", prepare_reconcile: "prepare",
		entity_upsert: "entity", entity_lock: "entity",
		evidence_insert: "evidence", evidence_refs: "evidence", evidence_prune: "evidence",
		baseline_rebuild_partial: "baseline", baseline_rebuild_full: "baseline",
		baseline_chunk: "baseline", baseline_system: "baseline", baseline_maintenance: "baseline",
		commit: "transaction", checkpoint: "transaction",
		spansh_digest_lookup: "prepare", spansh_parse: "prepare", spansh_queue_wait: "prepare",
	};
	expect(Object.fromEntries(names.map(name => [name, phaseFamily(name)]))).toEqual(expected);
	expect(phaseFamily("unknown_phase")).toBe("transaction");
});

test("family plots use independent ranges and follow the latency scale", async () => {
	await showFamilies();
	const ticks = (family: string) => [...chart(family).querySelectorAll("g > text")].map(text => text.textContent);
	const logTicks = ticks("baseline");
	expect(logTicks.at(-1)).toBeDefined();
	expect(logTicks.at(-1)).not.toBe(ticks("transaction").at(-1));
	await change(get(".controls label:nth-child(2) select"), "linear");
	expect(ticks("baseline")).not.toEqual(logTicks);
});

test("hidden families collapse and the time axis moves to the last visible plot", async () => {
	await showFamilies();
	for (const phase of membership.transaction) {
		await click(`All ${phase} series`);
		await click(`All ${phase} series`);
	}
	expect(plots().at(-1)?.textContent).toBe("transaction");
	expect(chart("transaction")).toBeNull();
	expect(timeAxes()).toEqual(["prepare"]);
	// The EDDN phase is also on by default.
	await click("All eddn · prepare_fallback series");
	await click("All eddn · prepare_fallback series");
	await click("All p50 series");
	await click("All p50 series");
	expect(plots().every(plot => !plot.querySelector("svg"))).toBe(true);
	expect(mount.textContent).toContain("No series selected");
});

test("pointer and keyboard inspection share the cursor and window across families", async () => {
	await showFamilies();
	const charts = Object.keys(membership).map(chart);
	const inspect = (target: SVGSVGElement, key: string) => act(async () => {
		target.dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true }) as unknown as Event);
	});
	const labels = () => plots().map(plot => plot.querySelector(".readout p")?.textContent);
	const cursors = () => charts.map(plot => plot.querySelector(".cursor")?.getAttribute("d"));
	const lastWindow = labels()[0];
	await inspect(charts[0], "Home");
	const firstWindow = labels()[0];
	expect(firstWindow).not.toBe(lastWindow);
	expect(labels()).toEqual(Array(4).fill(firstWindow));
	expect(cursors()[0]).toBeDefined();
	expect(new Set(cursors()).size).toBe(1);
	await inspect(charts[1], "ArrowRight");
	expect(labels()[0]).not.toBe(firstWindow);
	expect(new Set(labels()).size).toBe(1);
	Object.defineProperty(charts[2], "getScreenCTM", { value: () => new window.DOMMatrix() });
	await act(async () => {
		charts[2].dispatchEvent(new window.PointerEvent("pointermove", { clientX: 306, bubbles: true }) as unknown as Event);
	});
	expect(labels()).toEqual(Array(4).fill(lastWindow));
	expect(new Set(cursors()).size).toBe(1);
});

test("phase colors and legend selections carry across layouts", async () => {
	const classes = () => plots().flatMap(plot => [...plot.querySelectorAll("svg g.series")]
		.map(line => line.getAttribute("class"))).sort();
	await click("All p50 series");
	const combined = classes();
	await change(layout(), "family");
	expect(classes()).toEqual(combined);
	await click("eddn · prepare_fallback p50");
	const grouped = classes();
	expect(grouped).toHaveLength(combined.length - 1);
	await change(layout(), "combined");
	expect(classes()).toEqual(grouped);
});

test("By family persists when the view remounts", async () => {
	await showFamilies();
	await render("reloaded");
	expect(layout().value).toBe("family");
	expect(plots()).toHaveLength(4);
});
