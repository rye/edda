import { expect, test } from "bun:test";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { unknownDay } from "../src/next/explorer/tile-format";
import { buildPyramid, type SyntheticSystem } from "./explorer-fixtures";
import { explorer, today, type Explorer } from "./explorer-page";
import { estimatesAnswer, neighborhood } from "./potential-fixtures";

/** Three systems with a scan and twelve without one in a row, 10 ly apart, of which every other one is known from plotted routes alone. */
const systems: SyntheticSystem[] = [
	...[1, 2, 3].map(i => ({ address: BigInt(2000 + i), x: 100, y: 0, z: 100 + 3 * i, seenDay: today - 40, flags: 0 })),
	...Array.from({ length: 12 }, (_, i) => ({ address: BigInt(3001 + i), x: 110 + 10 * i, y: 0, z: 100, seenDay: i % 2 ? unknownDay : today - 40, flags: 4 })),
];
const tiles = (format: 2 | 3 = 3): Explorer => ({ status: "available", pyramid: buildPyramid(systems, { format }), format });
const readSystems = (asked: string[][] = [], scanned: readonly string[] = []) => (body: Record<string, unknown>) => {
	const addresses = body.systems as string[];
	asked.push(addresses);
	return Response.json({ systems: addresses.map(address => ({
		address, name: `Synthuea ${address}`, position_ly: [0, 0, 0], star_class: address === "3002" ? "TTS" : "K",
		body_count: scanned.includes(address) ? 4 : null, updated_at: Number(address) % 2 ? "2026-11-02T12:00:00Z" : null,
	})) });
};
const camera: Camera = { mode: "2d", target: { x: 100, y: 0, z: 100 }, distance: 300, yaw: 0, pitch: 60 };
const view = "/explorer?m=2d&t=100,0,100&d=300&yaw=0&pitch=60&layer=potential";
type Page = Parameters<Parameters<typeof explorer>[2]>[0];
const list = ({ all }: Page) => all(".explorer-unscanned > li");
const names = (page: Page) => list(page).map(item => item.querySelector("strong")!.textContent);
const status = ({ get }: Page) => get(".explorer-nearest > [role=status]")!.textContent;
const button = ({ all }: Page, label: string) => all(".explorer-panels button").find(({ textContent }) => textContent === label)!;

test("the panel lists the nearest stars without a scan, says what they are and leaves out one that has a scan by now", async () => {
	const asked: string[][] = [];
	await explorer(view, { explorer: tiles(), readSystems: readSystems(asked, ["3003"]) }, async page => {
		await page.waitFor(() => list(page).length === 10);
		expect(asked).toHaveLength(1);
		expect(names(page)).toEqual([1, 2, 4, 5, 6, 7, 8, 9, 10, 11].map((n, i) => `${i + 1}. Synthuea ${3000 + n}`));
		expect(status(page)).toBe("The 10 nearest to the middle of the view");
		const [first, second] = list(page).map(({ textContent }) => textContent!);
		expect(first).toContain("10 ly");
		expect(first).toContain("K star · visited");
		expect(second).toContain("known only from a plotted route");
		expect(second).toContain("T Tauri");
		expect(page.get(".explorer-nearest")!.textContent).toContain("a first discovery is a chance and not a promise");
		expect(page.get(".explorer-nearest")!.textContent).not.toContain("The map wasn’t updated");
		expect(page.get(".explorer-legend")!.textContent).toContain("Stars without a scan");
		expect(page.all(".explorer-unscanned [aria-label^='Copy']")[0].getAttribute("aria-label")).toBe("Copy Synthuea 3001");
		// The estimates are an advanced part that nobody asked for.
		expect(page.get(".explorer-potential")).toBeNull();
		expect(page.fetched.some(({ path }) => path.includes("boxel"))).toBe(false);
	});
});

test("a press on empty space looks there, and a press on a star selects it", async () => {
	await explorer(view, { explorer: tiles(), readSystems: readSystems() }, async page => {
		const { get, pointer, waitFor, search } = page, canvas = get(".explorer-map")!;
		await waitFor(() => list(page).length === 10);
		const press = async (x: number, z: number) => {
			const at = project(projection(camera, { width: 960, height: 640 }), { x, y: 0, z })!;
			await pointer(canvas, "pointerdown", at.x, at.y);
			await pointer(canvas, "pointerup", at.x, at.y);
		};
		await press(205, 160);
		await waitFor(() => status(page) === "The 10 nearest to the spot that you pressed" && names(page)[0] === "1. Synthuea 3010");
		expect(get<HTMLSelectElement>(".explorer-nearest select")!.value).toBe("spot");
		expect(search().system).toBeUndefined();
		// The way back.
		await page.setSelect(get<HTMLSelectElement>(".explorer-nearest select")!, "view");
		await waitFor(() => names(page)[0] === "1. Synthuea 3001");
		await press(120, 100);
		await waitFor(() => search().system === "3002");
	});
});

test("the list begins at the commander, flies to a star and takes the list to the planner", async () => {
	const commander = () => ({ confirmed_location: { system_name: "Synthuea Start", system_address: "1", star_pos_ly: [225, 0, 100], observation: { observed_at: "2026-12-01T00:00:00Z" } } });
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), commander }, async page => {
		const { click, waitFor, search } = page;
		await waitFor(() => status(page)?.includes("your last confirmed position") && list(page).length === 10);
		expect(names(page)[0]).toBe("1. Synthuea 3012");
		await click(list(page)[2].querySelector("[aria-label^='Fly to']")!);
		await waitFor(() => search().system === "3010");
		await click(button(page, "Plan expedition to these"));
		const planner = page.all("h2").find(({ textContent }) => textContent === "Plan expedition")!.closest("section")!;
		expect(planner.textContent).toContain("Synthuea Start");
		// The panel stays as it was behind the planner.
		expect(page.get(".explorer-nearest")!.closest("[hidden]")).not.toBeNull();
	});
});

test("a link to a star lists what is around it, also if the commander is elsewhere", async () => {
	const commander = () => ({ confirmed_location: { system_name: "Synthuea Start", system_address: "1", star_pos_ly: [225, 0, 100], observation: { observed_at: "2026-12-01T00:00:00Z" } } });
	await explorer(`${view}&system=3001`, { explorer: tiles(), readSystems: readSystems(), commander }, async page => {
		await page.waitFor(() => list(page).length === 10 && page.all(".explorer-nearest option").length === 2);
		expect([status(page), names(page)[0]]).toEqual(["The 10 nearest to the middle of the view", "1. Synthuea 3001"]);
	});
});

test("the estimates of unlisted systems open when asked for, and the browser remembers it", async () => {
	await explorer(view, { explorer: tiles(), readSystems: readSystems(), potential: (_, body) => Response.json(estimatesAnswer(body, neighborhood)) }, async page => {
		await page.waitFor(() => list(page).length === 10);
		const box = page.get<HTMLInputElement>(".explorer-unscanned-more input")!;
		expect(box.checked).toBe(false);
		await page.click(box);
		await page.waitFor(() => page.get(".explorer-potential > [role=status]")?.textContent?.startsWith("About"));
		expect(page.get(".explorer-potential h2")!.textContent).toBe("Estimated unlisted systems");
		expect(page.window.localStorage.getItem("eddington.explorer.estimates")).toBe("true");
		await page.click(box);
		expect(page.get(".explorer-potential")).toBeNull();
	});
});

test("a map from before the count says that it knows only stars from plotted routes", async () => {
	await explorer(view, { explorer: tiles(2), readSystems: readSystems() }, async page => {
		await page.waitFor(() => list(page).length > 0);
		expect(names(page)).toEqual([2, 4, 6, 8, 10, 12].map((n, i) => `${i + 1}. Synthuea ${3000 + n}`));
		expect(page.get(".explorer-nearest")!.textContent).toContain("The map wasn’t updated for this yet. It shows only the stars that are known from plotted routes alone");
	});
});

test("without tiles or names the panel says so, and the map stays", async () => {
	await explorer(view, { explorer: { status: "not_built" } }, async page => {
		await page.waitFor(() => status(page) === "The list needs the detailed map, which is not ready yet.");
		expect(list(page)).toHaveLength(0);
	});
	await explorer(view, { explorer: tiles(), readSystems: () => new Response(null, { status: 503 }) }, async page => {
		await page.waitFor(() => list(page).length === 10);
		expect(page.get(".explorer-nearest")!.textContent).toContain("Their names could not be read now");
		expect(page.all(".explorer-unscanned [aria-label^='Copy']")).toHaveLength(0);
	});
});
