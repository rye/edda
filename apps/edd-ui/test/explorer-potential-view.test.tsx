import { expect, test } from "bun:test";
import { act } from "react";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems, type Explorer } from "./explorer-page";
import { estimatesAnswer, gapsAnswer, neighborhood, type AskedBounds } from "./potential-fixtures";

const tiles = (): Explorer => ({ status: "available", pyramid: buildPyramid(fixtureSystems) });
type Asked = { kind: string; body: Record<string, unknown>; signal: AbortSignal };
/** A server with made-up estimates that writes down what it is asked. */
const server = (asked: Asked[], at = neighborhood) => (kind: string, body: Record<string, unknown>, signal: AbortSignal) => {
	asked.push({ kind, body, signal });
	return Response.json(kind === "boxel-gaps" ? gapsAnswer(body, at) : estimatesAnswer(body, at));
};
const boundsOf = ({ body }: Asked) => body.bounds as AskedBounds;
const view = (mode: string, more = "") => `/explorer?m=${mode}&t=100,10,200&d=600&yaw=0&pitch=60${more}`;
const option = (all: (selector: string) => Element[], label: string) => all('[aria-label="Color by"] button').find(({ textContent }) => textContent === label)!;
const button = (panel: Element, label: string) => [...panel.querySelectorAll("button")].find(({ textContent }) => textContent === label)!;
const status = (get: (selector: string) => Element | null) => get(".explorer-potential > [role=status]")?.textContent ?? "";
const facts = (panel: Element) => Object.fromEntries([...panel.querySelectorAll("div:not(.explorer-cube) > .explorer-potential-facts > div")].map(row => [row.querySelector("dt")!.textContent, row.querySelector("dd")!.textContent]));

for (const mode of ["2d", "3d"]) test(`choosing the exploration potential reads estimates of the view once, says what they are and names candidates in ${mode}`, async () => {
	const asked: Asked[] = [];
	await explorer(view(mode), { estimates: true, explorer: tiles(), potential: server(asked) }, async ({ get, all, click, waitFor, search, key, pointer, text }) => {
		await waitFor(() => get(".explorer-about")!.textContent!.includes("4 points"));
		await act(async () => { await Bun.sleep(600); });
		// Nothing is read before somebody chooses it.
		expect(asked).toEqual([]);
		expect(get(".explorer-potential")).toBeNull();
		await click(option(all, "Exploration potential"));
		await waitFor(() => status(get).startsWith("About"));
		expect(search().layer).toBe("potential");
		expect(option(all, "Exploration potential").getAttribute("aria-pressed")).toBe("true");
		expect(asked).toHaveLength(1);
		expect(asked[0]).toMatchObject({ kind: "boxel-estimates", body: { size_class: "d", bounds: { low_ly: [expect.any(Number), -25, expect.any(Number)], high_ly: [expect.any(Number), 55, expect.any(Number)] } } });
		const panel = get(".explorer-potential")!;
		// The bounds are three-dimensional, and what is known is apart from what is estimated.
		expect(panel.textContent).toContain("Y -25 to 55");
		expect(panel.textContent).toContain("Nothing above or below them is counted");
		const { [`Known systems of class d`]: known, "Estimated additional systems": more, "Of these, gaps in the numbers": gaps, "Of these, above the highest numbers": beyond } = facts(panel);
		expect(Number(known.replaceAll(",", ""))).toBeGreaterThan(0);
		expect(Number(more.replaceAll(",", ""))).toBeCloseTo(Number(gaps.replaceAll(",", "")) + Number(beyond.replaceAll(",", "")), 0);
		expect(panel.textContent).toContain("Ranges of several cubes cannot be added");
		expect(panel.textContent).toMatch(/Records read .*newest report .*calculation 1\..*generation 7/);
		// The key has the unit and tells each state in words.
		const legend = get(".explorer-potential-key")!.textContent!;
		for (const part of ["More systems likely per 80 ly cube, class d", "Low, under 2", "Some, 2 to under 10", "High, 10 or more", "Little evidence", "No estimate", "Not read"]) expect(legend).toContain(part);
		expect(panel.textContent).toContain("Accuracy in the galaxy is unknown");
		expect(legend).not.toContain("Last seen");
		// The best cube, with a keyboard or a press in the list. Its names are only read when asked for.
		const best = panel.querySelector(".explorer-potential-list button")!;
		expect(best.textContent).toMatch(/^About \d+(\.\d)? more systemsLikely \d+ to \d+/);
		await click(best);
		expect(best.getAttribute("aria-pressed")).toBe("true");
		const cube = get(".explorer-cube")!;
		expect(cube.textContent).toContain("Gaps in the numbers2 in the estimate");
		expect(asked).toHaveLength(1);
		await click(button(cube, "Find names"));
		await waitFor(() => get(".explorer-names [aria-label^='Copy']"));
		expect(asked).toHaveLength(2);
		expect(asked[1]).toMatchObject({ kind: "boxel-gaps", body: { size_classes: ["d"], limit: 20 } });
		const { low_ly, high_ly } = boundsOf(asked[1]);
		expect(high_ly.map((high, axis) => high - low_ly[axis])).toEqual([80, 80, 80]);
		expect(all(".explorer-names [aria-label^='Copy']").map(copy => copy.getAttribute("aria-label"))).toEqual(["Copy Synthuea AB-C d4-2", "Copy Synthuea AB-C d4-4"]);
		expect(get(".explorer-names")!.textContent).toContain("The system can be anywhere in its 80 ly cube, if it exists");
		// The names are leads. They change no number, and are no systems that the map could select.
		expect(facts(panel)["Estimated additional systems"]).toBe(more);
		expect(text()).not.toContain("System inspector");
		// Escape closes the cube, and Enter opens the one at the center of the map.
		await key("Escape");
		expect(get(".explorer-cube")).toBeNull();
		await pointer(get(".explorer-map")!, "pointerdown", 700, 330);
		await pointer(get(".explorer-map")!, "pointerup", 700, 330);
		expect(get(".explorer-cube")).not.toBeNull();
		expect(search().system).toBeUndefined();
	});
});

test("a new view drops the answer for the last one, however late that comes", async () => {
	const asked: Asked[] = [], held: PromiseWithResolvers<Response>[] = [];
	const potential = (kind: string, body: Record<string, unknown>, signal: AbortSignal) => {
		asked.push({ kind, body, signal });
		held.push(Promise.withResolvers());
		return held.at(-1)!.promise;
	};
	const one = (value: number) => () => ({ beyond: value });
	await explorer(view("2d", "&layer=potential"), { estimates: true, explorer: tiles(), potential }, async ({ get, key, waitFor }) => {
		await waitFor(() => asked.length === 1);
		expect(status(get)).toBe("Estimating…");
		for (let i = 0; i < 4; i++) await key("ArrowRight");
		await waitFor(() => asked.length === 2);
		expect(asked[0].signal.aborted).toBe(true);
		expect(boundsOf(asked[1]).low_ly[0]).toBeGreaterThan(boundsOf(asked[0]).low_ly[0]);
		await act(async () => held[1].resolve(Response.json(estimatesAnswer(asked[1].body, one(3)))));
		const cubes = estimatesAnswer(asked[1].body, one(3)).boxels.length;
		await waitFor(() => status(get) === `About ${3 * cubes} more systems of class d in ${cubes} cubes`);
		await act(async () => held[0].resolve(Response.json(estimatesAnswer(asked[0].body, one(50)))));
		await act(async () => { await Bun.sleep(50); });
		expect(status(get)).toBe(`About ${3 * cubes} more systems of class d in ${cubes} cubes`);
		// While the next view is read, no number of the last one stays in the panel.
		for (let i = 0; i < 4; i++) await key("ArrowRight");
		await waitFor(() => asked.length === 3);
		expect(status(get)).toBe("Estimating…");
		expect(get(".explorer-potential-facts")).toBeNull();
	});
});

test("zoom, size class, height and a drawn box change what is asked, and nothing adds up between them", async () => {
	const asked: Asked[] = [];
	await explorer(view("2d", "&layer=potential"), { estimates: true, explorer: tiles(), potential: server(asked, () => ({ numbers: [0, 2], beyond: 4 })) },
		async ({ get, all, key, click, waitFor, setSelect, pointer }) => {
			await waitFor(() => status(get).startsWith("About"));
			const panel = get(".explorer-potential")!;
			const cubes = () => { const { low_ly, high_ly } = boundsOf(asked.at(-1)!); return (high_ly[0] - low_ly[0]) * (high_ly[2] - low_ly[2]) / (high_ly[1] - low_ly[1]) ** 2; };
			// One layer of one class: five systems for each cube, one of them a gap.
			const agree = async () => {
				await waitFor(() => status(get).startsWith("About"));
				expect(facts(panel)["Estimated additional systems"].replaceAll(",", "")).toBe(String(5 * cubes()));
				expect(facts(panel)["Of these, gaps in the numbers"].replaceAll(",", "")).toBe(String(cubes()));
			};
			await agree();
			const first = facts(panel);
			const classes = panel.querySelector("select")!;
			await setSelect(classes, "c");
			await waitFor(() => asked.length === 2);
			expect(asked[1].body.size_class).toBe("c");
			await agree();
			expect(panel.textContent).toContain("Known systems of class c");
			// Back to the class before, whose answer is still there. The two were never one sum.
			await setSelect(classes, "");
			await waitFor(() => panel.textContent!.includes("Known systems of class d"));
			expect([facts(panel), asked.length]).toEqual([first, 2]);
			await click(button(panel, "Higher"));
			await waitFor(() => boundsOf(asked.at(-1)!).low_ly[1] === 55);
			await agree();
			// A wide view takes the next class, and one that is wider still says that it has only the middle.
			for (let i = 0; i < 6; i++) await key("-");
			await waitFor(() => asked.at(-1)!.body.size_class === "e");
			await agree();
			for (let i = 0; i < 4; i++) await key("-");
			await waitFor(() => panel.textContent!.includes("This is only the middle of the view. Zoom in for the rest."));
			await agree();
			expect(status(get)).toContain("Center only");
			expect(cubes()).toBeLessThanOrEqual(512);
			// The names of so many cubes are not looked up at once.
			expect(panel.textContent).toContain("For names, choose a cube or an area of at most 1,280 ly");
			// Near the first zoom again, with an answer that is still there or one new request.
			const sent = asked.length;
			for (let i = 0; i < 10; i++) await key("+");
			await waitFor(() => panel.textContent!.includes("Known systems of class d"));
			await waitFor(() => status(get).startsWith("About"));
			expect(asked.length - sent).toBeLessThanOrEqual(1);
			await click(button(panel, "Draw box"));
			const canvas = get(".explorer-map")!;
			for (const [name, x, y] of [["pointerdown", 480, 320], ["pointermove", 560, 380], ["pointerup", 560, 380]] as const) await pointer(canvas, name, x, y);
			await waitFor(() => status(get).startsWith("About") && cubes() <= 9);
			await agree();
			expect((all(".explorer-potential input[type=radio]")[1] as HTMLInputElement).checked).toBe(true);
			const drawn = asked.length;
			// The box stays where it is while the view moves away.
			await key("ArrowRight");
			await act(async () => { await Bun.sleep(700); });
			expect(asked).toHaveLength(drawn);
			await click(button(panel, "Find names in these cubes"));
			await waitFor(() => get(".explorer-names [aria-label^='Copy']"));
			expect(boundsOf(asked.at(-1)!)).toEqual(boundsOf(asked[drawn - 1]));
			expect(all(".explorer-names [aria-label^='Copy']")).toHaveLength(cubes());
		});
});

test("partial coverage stays visible with the panel closed and an unread search cannot rule out gaps", async () => {
	const potential = (kind: string, body: Record<string, unknown>) => {
		let index = 0;
		return Response.json(kind === "boxel-gaps"
			? { search_complete: false, unread: [{}], boxels: [] }
			: estimatesAnswer(body, () => {
				index++;
				if (index === 1) return { state: "unavailable" };
				if (index === 2) return { state: "insufficient" };
				return { numbers: [0, 2], beyond: 3 };
			}));
	};
	await explorer(view("2d", "&layer=potential"), { estimates: true, explorer: tiles(), potential }, async ({ get, click, waitFor }) => {
		await waitFor(() => get(".explorer-potential-list button"));
		const toggle = get(".explorer-potential h2 button")!;
		await click(toggle);
		expect(toggle.getAttribute("aria-expanded")).toBe("false");
		expect(status(get)).toContain("1 unread");
		expect(status(get)).toContain("1 without estimates");
		await click(toggle);
		await click(get(".explorer-potential-list button")!);
		await click(button(get(".explorer-cube")!, "Find names"));
		await waitFor(() => get(".explorer-names [role=status]")?.textContent?.includes("Incomplete search"));
		expect(get(".explorer-names")!.textContent).not.toContain("No gaps in the known numbers");
	});
});

test("more names follow page by page without a repeated one, and a failed page keeps the others", async () => {
	const asked: Asked[] = [];
	let down = false;
	const numbers = () => ({ numbers: [0, 45], beyond: 1 });
	const potential = (kind: string, body: Record<string, unknown>, signal: AbortSignal) =>
		down && kind === "boxel-gaps" ? Response.json({ error: "galaxy_query_timeout" }, { status: 503 }) : server(asked, numbers)(kind, body, signal);
	await explorer(view("2d", "&layer=potential"), { estimates: true, explorer: tiles(), potential }, async ({ get, all, click, waitFor }) => {
		await waitFor(() => get(".explorer-potential-list button"));
		await click(get(".explorer-potential-list button")!);
		await click(button(get(".explorer-cube")!, "Find names"));
		const copies = () => all(".explorer-names [aria-label^='Copy']").map(copy => copy.getAttribute("aria-label"));
		await waitFor(() => copies().length === 20);
		expect(get(".explorer-names [role=status]")!.textContent).toBe("20 numbers without a public record so far.");
		down = true;
		await click(button(get(".explorer-names")!, "More names"));
		await waitFor(() => get(".explorer-names [role=status]")!.textContent!.startsWith("The search timed out."));
		expect(copies()).toHaveLength(20);
		down = false;
		await click(button(get(".explorer-names")!, "Try again"));
		await waitFor(() => copies().length === 40);
		await click(button(get(".explorer-names")!, "More names"));
		await waitFor(() => copies().length === 44);
		expect(new Set(copies()).size).toBe(44);
		expect(get(".explorer-names [role=status]")!.textContent).toBe("44 numbers without a public record.");
		expect(button(get(".explorer-names")!, "More names")).toBeUndefined();
	});
});

test("a server without estimates, one that is down and records that took too long all leave the map as it is", async () => {
	// This fixture's server does not know the route.
	await explorer(view("2d", "&layer=potential"), { estimates: true, explorer: tiles() }, async ({ get, all, click, waitFor, search, fetched }) => {
		await waitFor(() => status(get) === "This search is not available yet. The server needs an update first.");
		expect(get(".explorer-potential-facts")).toBeNull();
		expect(get(".explorer-caption")!.textContent).toContain("4 systems");
		expect(fetched.filter(({ path }) => path.endsWith("/boxel-estimates"))).toHaveLength(1);
		await click(option(all, "Last seen"));
		await waitFor(() => search().layer === "age");
		expect(get(".explorer-potential")).toBeNull();
	});
	const answers = [
		() => Response.json({ error: "galaxy_query_unavailable" }, { status: 503 }),
		(body: Record<string, unknown>) => Response.json(estimatesAnswer(body, () => ({ state: "unavailable" }))),
		(body: Record<string, unknown>) => Response.json(estimatesAnswer(body, () => ({ state: "insufficient" }))),
		(body: Record<string, unknown>) => Response.json(estimatesAnswer(body, () => ({ numbers: [0], beyond: 0 }))),
	];
	await explorer(view("3d", "&layer=potential"), { estimates: true, explorer: tiles(), potential: (_, body) => answers.shift()!(body) }, async ({ get, click, waitFor }) => {
		const again = () => click(button(get(".explorer-potential")!, "Try again"));
		await waitFor(() => status(get).startsWith("Search is unavailable."));
		await again();
		await waitFor(() => status(get) === "The records could not be read in time, so nothing is known about this area.");
		expect(get(".explorer-potential-facts")).toBeNull();
		await again();
		// It was read, and does not say enough. That is neither a failure nor an empty region.
		await waitFor(() => status(get).startsWith("Too little evidence for an estimate in this area. This does not mean that nothing is missing."));
		expect(button(get(".explorer-potential")!, "Try again")).toBeUndefined();
		expect(facts(get(".explorer-potential")!)["Estimated additional systems"]).toBeUndefined();
	});
	// Low potential is a statement of its own.
	await explorer(view("3d", "&layer=potential"), { estimates: true, explorer: tiles(), potential: (_, body) => Response.json(estimatesAnswer(body, () => ({ numbers: [0], beyond: 0 }))) },
		async ({ get, waitFor }) => waitFor(() => /^Fewer than 1 more system of class d in \d+ cubes$/.test(status(get))));
});

test("the other readings keep their colors, words and stale threshold after the exploration potential", async () => {
	const asked: Asked[] = [];
	await explorer(view("2d", "&age=6"), { estimates: true, explorer: tiles(), potential: server(asked) }, async ({ get, all, click, waitFor, search }) => {
		await waitFor(() => get(".explorer-age output")?.textContent === "6 months");
		const shown = () => [get(".explorer-legend")!.textContent, (get(".explorer-legend .density-ramp") as HTMLElement).style.background, all(".explorer-legend .explorer-swatch").map(swatch => (swatch as HTMLElement).style.background)];
		const stale = shown();
		await click(option(all, "Last seen"));
		await waitFor(() => search().layer === "age");
		const age = shown();
		await click(option(all, "Exploration potential"));
		await waitFor(() => status(get).startsWith("About"));
		// Two panels about two different things are never open at once.
		expect([search().age, get(".explorer-stale"), get(".explorer-age output")!.textContent]).toEqual([undefined, null, "Off"]);
		expect(get(".explorer-legend")!.textContent).not.toContain("Never dated");
		await click(option(all, "Last seen"));
		await waitFor(() => search().layer === "age");
		expect(shown()).toEqual(age);
		await click(option(all, "Stale share"));
		await waitFor(() => search().age === 6);
		expect(shown()).toEqual(stale);
		expect(get(".explorer-potential")).toBeNull();
		expect(get(".explorer-stale h2")!.textContent).toBe("Not seen in 6 months");
	});
});

test("a system in front of a cube is still what a press selects", async () => {
	const camera: Camera = { mode: "2d", target: { x: 100, y: 10, z: 200 }, distance: 600, yaw: 0, pitch: 60 };
	const { x, y } = project(projection(camera, { width: 960, height: 640 }), { x: 140, y: -5, z: 230 })!;
	await explorer(view("2d", "&layer=potential"), { estimates: true, explorer: tiles(), potential: server([]) }, async ({ get, waitFor, pointer, search }) => {
		await waitFor(() => status(get).startsWith("About") && get(".explorer-about")!.textContent!.includes("4 points"));
		await pointer(get(".explorer-map")!, "pointerdown", x, y);
		await pointer(get(".explorer-map")!, "pointerup", x, y);
		await waitFor(() => search().system === "1002");
		expect(get(".explorer-cube")).toBeNull();
	});
});

test("the panel starts folded in a narrow window, and its title and result stay", async () => {
	const { matchMedia } = globalThis;
	await explorer(view("2d"), { estimates: true, explorer: tiles(), potential: server([]) }, async ({ get, all, click, waitFor, window }) => {
		window.matchMedia = ((query: string) => ({ matches: query.includes("width < 52rem"), addEventListener() {}, removeEventListener() {} })) as never;
		await click(option(all, "Exploration potential"));
		await waitFor(() => status(get).startsWith("About"));
		const title = get(".explorer-potential h2 button")!;
		expect(title.getAttribute("aria-expanded")).toBe("false");
		expect(get(".explorer-potential .explorer-region")).toBeNull();
		// The legend has no place there, so the panel has the key.
		expect(get(".explorer-potential > .explorer-potential-key")!.textContent).toContain("High, 10 or more");
		await click(title);
		expect(title.getAttribute("aria-expanded")).toBe("true");
		expect(get(".explorer-potential .explorer-region")).not.toBeNull();
	});
	expect(globalThis.matchMedia).toBe(matchMedia);
});
