import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { BackfillView, defaultSeries, phaseTone, timingPhases } from "../src/next/backfill-view";
import { axis, latency, nearest, series, windows } from "../src/next/chart-data";
import { useFeed, type CoverageFeed, type ImportFeed, type TimingFeed } from "../src/next/feeds";
import { GalaxyView } from "../src/next/galaxy-view";
import { feedFixtures } from "./next-fixtures";

test("extracts latency and throughput series, and splits absent windows and absent values", () => {
	const points = [
		{ window_end: "900", p50_micros: "25", rows_per_second: 100 },
		{ window_end: "1200", p50_micros: null, rows_per_second: 0 },
		{ window_end: "1500", p50_micros: 100, rows_per_second: 200 },
		{ window_end: "2100", p50_micros: 10, rows_per_second: 50 },
	];
	const times = windows(points);
	expect(series(points, times, "p50_micros")).toEqual({
		field: "p50_micros", values: [25, null, 100, 10],
		segments: [[{ at: 900, value: 25 }], [{ at: 1500, value: 100 }], [{ at: 2100, value: 10 }]],
	});
	expect(series(points, times, "rows_per_second").segments.map(value => value.length)).toEqual([3, 1]);
	for (const field of ["p90_micros", "p99_micros"] as const) {
		expect(series(points, times, field)).toEqual({ field, values: [null, null, null, null], segments: [] });
	}
});

test("generates common log and linear axes, latency units and nearest hover windows", () => {
	const log = axis([0, 10, 100, 1000], true);
	expect(log.ticks).toEqual([0, 10, 100, 1000]);
	expect(log.position(0)).toBe(0);
	expect(log.position(100) - log.position(10)).toBeCloseTo(log.position(1000) - log.position(100));
	const linear = axis([0, 4000], false);
	expect(linear.ticks).toEqual([0, 1000, 2000, 3000, 4000]);
	expect(linear.position(1000)).toBe(.25);
	expect(latency(250)).toBe("250 µs");
	expect(latency(1500)).toBe("1.5 ms");
	expect(nearest([], 8)).toBe(-1);
	const times = [100, 400, 1000];
	expect([-5, 250, 251, 800, 1050].map(at => nearest(times, at))).toEqual([0, 0, 1, 2, 2]);
});

test("phase colors follow the entity, and defaults pick the preferred phases from both sources", () => {
	const known = ["chunk_write", "commit", "checkpoint", "decode", "entity_upsert", "evidence_insert", "entity_lock", "evidence_refs"];
	expect(known.map(name => phaseTone(name, "import"))).toEqual(known.map((_, slot) => `hue-${slot}`));
	for (const name of ["apply", "evidence_prune", "baseline_chunk", "baseline_system", "baseline_maintenance", "unknown_phase"]) {
		expect(phaseTone(name, "import")).toMatch(/^hue-[0-7] marked$/);
	}
	expect(phaseTone("commit", "eddn")).toBe("hue-1 source-eddn");
	expect(phaseTone("unknown_phase", "import")).toBe(phaseTone("unknown_phase", "import"));
	const point = { window_end: 60, p50_micros: 1, max_micros: 2 };
	const phases = timingPhases(["decode", "commit", "chunk_write", "checkpoint"].flatMap(phase => ["import", "eddn"].map(source_kind =>
		({ source_kind, phase, latest: point, trend: [point] }))));
	expect(phases.find(phase => phase.phase === "commit" && phase.source_kind === "eddn")?.label).toBe("eddn · commit");
	const defaults = [...defaultSeries(phases)].map(id => JSON.parse(id.slice(0, id.lastIndexOf(":")))[1] + id.slice(id.lastIndexOf(":")));
	expect(new Set(defaults)).toEqual(new Set(["chunk_write", "commit", "checkpoint"].flatMap(name =>
		[`${name}:p99_micros`, `${name}:max_micros`])));
	expect(defaults).toHaveLength(12);
});

test("Galaxy and Backfill retain mounted cards, charts, focus, and the shared scale across a poll", async () => {
	const window = new Window({ url: "http://fixture.test", settings: { disableJavaScriptEvaluation: true } });
	let fixture = feedFixtures();
	let timingFetches = 0;
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const settings = {
		window, document: window.document, DOMPoint: window.DOMPoint, IS_REACT_ACT_ENVIRONMENT: true,
		fetch: async (path: string) => {
			const name = path.split("/").at(-1) as keyof typeof fixture;
			if (name === "write-timing") timingFetches++;
			return Response.json(fixture[name]);
		},
	};
	const previous = Object.fromEntries(Object.keys(settings).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(settings)) {
		Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	}
	notifyManager.setScheduler(queueMicrotask);
	try {
		const { createRoot } = await import("react-dom/client");
		const mount = document.createElement("div");
		document.body.append(mount);
		const root = createRoot(mount);
		function SyntheticDashboard() {
			const credentials = { revision: 0 };
			const coverage = useFeed<CoverageFeed>("coverage", credentials);
			const imports = useFeed<ImportFeed>("imports", credentials);
			const timing = useFeed<TimingFeed>("write-timing", credentials);
			return <>
				<GalaxyView {...coverage} />
				<BackfillView imports={imports.data} timing={timing.data} />
			</>;
		}
		const refetch = async () => act(async () => {
			await client.refetchQueries();
		});
		try {
			await act(async () => root.render(<QueryClientProvider client={client}>
				<SyntheticDashboard />
			</QueryClientProvider>));
			const get = <T extends Element>(selector: string) => mount.querySelector<T>(selector)!;
			const snapshot = get('[data-snapshot="store"]');
			const canvas = get('[data-snapshot="store"] canvas');
			const checkpoint = get("[data-checkpoint]");
			const card = get("[data-import]");
			const scale = get<HTMLSelectElement>('.backfill .panel:nth-child(2) .controls label:nth-child(2) select');
			const plot = '[data-metric="latency"]';
			const chart = get<SVGSVGElement>(`${plot} .plot-frame svg`);
			const throughput = get('[data-metric="throughput"] .plot-frame svg');
			const press = (label: string) => get<HTMLButtonElement>(`button[aria-label="${label}"]`);
			const click = async (button: HTMLButtonElement) => act(async () => button.click());
			const selected = () => mount.querySelectorAll('.legend .series[aria-pressed="true"]').length;
			expect(mount.querySelectorAll(plot)).toHaveLength(1);
			expect(mount.querySelectorAll(".legend")).toHaveLength(1);
			expect(selected()).toBe(6);
			expect(press("store p99").getAttribute("aria-pressed")).toBe("true");
			expect(press("store p50").getAttribute("aria-pressed")).toBe("false");
			await click(press("All p50 series"));
			expect(selected()).toBe(9);
			await click(press("All store series"));
			expect(selected()).toBe(10);
			await click(press("All store series"));
			expect(selected()).toBe(6);
			await click(get(".legend-heading button"));
			expect(selected()).toBe(6);
			await click(press("store p50"));
			expect(selected()).toBe(7);
			expect(window.localStorage.getItem("edda-backfill-latency-series")).toContain("p50_micros");
			expect(timingFetches).toBe(1);
			expect(snapshot.textContent).toContain("142");
			expect(checkpoint.textContent).toContain("Restarted");
			expect(card.textContent).toContain("100");
			const change = async (select: HTMLSelectElement, value: string) => act(async () => {
				select.value = value;
				select.dispatchEvent(new window.Event("change", { bubbles: true }) as unknown as Event);
			});
			await change(get('[data-snapshot="store"] .controls label:nth-child(2) select'), "populated");
			await change(scale, "linear");
			chart.focus();
			await act(async () => {
				chart.dispatchEvent(new window.KeyboardEvent("keydown", { key: "End", bubbles: true }) as unknown as Event);
			});
			const readout = get(`${plot} .readout`);
			const announcement = get(`${plot} [aria-live]`);
			const spoken = announcement.textContent;
			const cursor = chart.querySelector(".cursor")?.getAttribute("d");
			expect(cursor).toBeDefined();
			expect(spoken).toContain("store p50 243 µs");
			expect(get('.table-frame').textContent).toContain("Unavailable");
			expect(chart.querySelector(".p50_micros path")?.getAttribute("d")).toMatch(/^M \S+ \S+ V \S+ H /);
			expect(chart.querySelector(".max_micros path")?.getAttribute("d")).toMatch(/L /);
			expect(chart.querySelectorAll(".p50_micros path")).toHaveLength(2);
			expect(readout.querySelector("li:first-child")?.textContent).toContain("store Max");
			expect(readout.querySelector("li:last-child")?.textContent).toBe("store p99 unavailable");
			expect(readout.textContent).toContain("243 µs");
			fixture = feedFixtures(7);
			await refetch();
			expect(timingFetches).toBe(2);
			expect(get(`${plot} .readout`).textContent).toContain("250 µs");
			expect(get('[data-snapshot="store"]').textContent).toContain("149");
			expect(get("[data-checkpoint]").textContent).toContain("207");
			expect(get("[data-import]").textContent).toContain("107");
			expect(snapshot).toBe(get('[data-snapshot="store"]'));
			expect(canvas).toBe(get('[data-snapshot="store"] canvas'));
			expect(canvas.getAttribute("aria-label")).toContain("Populated");
			expect(checkpoint).toBe(get("[data-checkpoint]"));
			expect(card).toBe(get("[data-import]"));
			expect(chart === get(`${plot} .plot-frame svg`)).toBe(true);
			expect(throughput).toBe(get('[data-metric="throughput"] .plot-frame svg'));
			expect(scale.value).toBe("linear");
			expect(selected()).toBe(7);
			expect(chart.querySelector(".cursor")?.getAttribute("d")).toBe(cursor);
			expect(announcement.textContent).toBe(spoken);
			expect(document.activeElement).toBe(chart);
			const latest = readout.textContent;
			await act(async () => {
				chart.dispatchEvent(new window.KeyboardEvent("keydown", { key: "Home", bubbles: true }) as unknown as Event);
			});
			expect(readout.textContent).not.toBe(latest);
			expect(readout.textContent).toContain("store p99 unavailable");
			const membership = [
				["baseline", ["baseline_chunk", "baseline_system", "baseline_maintenance"]],
				["entity", ["entity_upsert"]],
				["prepare", ["prepare_fallback"]],
				["transaction", ["chunk_write", "commit", "checkpoint"]],
			] as const;
			const template = fixture["write-timing"].phases![0];
			const timing = { ...fixture["write-timing"], phases: membership.flatMap(([family, names]) =>
				names.map(phase => ({
					...template, phase,
					trend: template.trend.map(point => ({
						...point, p50_micros: Number(point.p50_micros) * (family === "baseline" ? 10000 : 1),
					})),
				}))) };
			const renderTiming = async (key: string) => act(async () => root.render(<BackfillView key={key} timing={timing} />));
			await renderTiming("family fixture");
			const layout = () => get<HTMLSelectElement>('.backfill .panel:nth-child(2) .controls select');
			const plots = () => [...mount.querySelectorAll<HTMLElement>(plot)];
			const classes = (element: Element) => [...element.querySelectorAll("svg g.series")]
				.map(line => line.getAttribute("class")).sort();
			expect(layout().value).toBe("combined");
			await click(press("All p50 series"));
			const combined = classes(plots()[0]);
			await change(layout(), "family");
			expect(plots().map(plot => plot.querySelector("figcaption")?.textContent)).toEqual(membership.map(([name]) => name));
			for (const [family, names] of membership) {
				const lines = get(`[aria-label="${family} values"] ul`).textContent;
				for (const phase of timing.phases) {
					expect(lines.includes(phase.phase)).toBe((names as readonly string[]).includes(phase.phase));
				}
				const source = get(`svg[aria-label="${family}"]`);
				expect([...source.querySelectorAll("text")].some(text => text.textContent.endsWith("UTC"))).toBe(family === "transaction");
			}
			expect(plots().flatMap(classes).sort()).toEqual(combined);
			expect(get('[aria-label="Latency data table"]').textContent).toContain("baseline_chunkbaseline");
			const charts = [...mount.querySelectorAll<SVGSVGElement>(`${plot} svg`)];
			const inspect = (target: SVGSVGElement, key: string) => act(async () => {
				target.dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true }) as unknown as Event);
			});
			const windowLabels = () => plots().map(plot => plot.querySelector(".readout p")?.textContent);
			const cursors = () => charts.map(chart => chart.querySelector(".cursor")?.getAttribute("d"));
			const lastWindow = windowLabels()[0];
			await inspect(charts[0], "Home");
			const firstWindow = windowLabels()[0];
			expect(firstWindow).not.toBe(lastWindow);
			expect(windowLabels()).toEqual(Array(4).fill(firstWindow));
			expect(cursors()[0]).toBeDefined();
			expect(new Set(cursors()).size).toBe(1);
			await inspect(charts[1], "ArrowRight");
			expect(windowLabels()[0]).not.toBe(firstWindow);
			expect(new Set(windowLabels()).size).toBe(1);
			Object.defineProperty(charts[2], "getScreenCTM", { value: () => new window.DOMMatrix() });
			await act(async () => {
				charts[2].dispatchEvent(new window.PointerEvent("pointermove", { clientX: 306, bubbles: true }) as unknown as Event);
			});
			expect(windowLabels()).toEqual(Array(4).fill(lastWindow));
			expect(new Set(cursors()).size).toBe(1);
			await click(press("prepare_fallback p50"));
			expect(plots()[2].textContent).toBe("prepare");
			expect(plots()[2].querySelector("svg")).toBeNull();
			const grouped = plots().flatMap(classes).sort();
			await change(layout(), "combined");
			expect(classes(plots()[0])).toEqual(grouped);
			await change(layout(), "family");
			await renderTiming("reloaded family fixture");
			expect(layout().value).toBe("family");
			expect(plots().flatMap(classes).sort()).toEqual(grouped);
		} finally {
			await act(async () => root.unmount());
			client.clear();
		}
	} finally {
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}, 20000);
