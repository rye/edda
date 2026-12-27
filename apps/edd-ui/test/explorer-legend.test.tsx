import { expect, test } from "bun:test";
import { act } from "react";
import "./parts";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems, type Explorer } from "./explorer-page";

const tiles = (): Explorer => ({ status: "available", pyramid: buildPyramid(fixtureSystems) });
const near = "/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45";
type Fixture = Parameters<Parameters<typeof explorer>[2]>[0];
const toggle = ({ all }: Fixture) => all(".explorer-toolbar > button").at(-1) as HTMLButtonElement;
/** What of the map's explanation shows. */
const parts = ({ get }: Fixture) => [".explorer-legend", ".explorer-position", ".explorer-caption"].map(part => !!get(part));

test("one button and H hide and show the legend and the status, and the browser remembers it", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		const { get, click, key, waitFor, window, router } = page;
		await waitFor(() => get(".explorer-caption")?.textContent?.startsWith("4 systems"));
		const button = toggle(page);
		expect([button.textContent, ...parts(page)]).toEqual(["Hide legend", true, true, true]);
		await act(async () => button.focus());
		await click(button);
		expect([button.textContent, ...parts(page)]).toEqual(["Show legend", false, false, false]);
		// The same button stays there and keeps the focus.
		expect(document.activeElement === button && button.isConnected).toBe(true);
		expect(window.localStorage.getItem("eddington.explorer.legend")).toBe("false");
		// What is remembered holds when the map opens again.
		await act(async () => { await router.navigate({ to: "/account" }); });
		await waitFor(() => !get(".explorer"));
		await act(async () => { await router.navigate({ to: "/explorer" }); });
		await waitFor(() => get(".explorer-map"));
		expect([toggle(page).textContent, ...parts(page)]).toEqual(["Show legend", false, false, false]);
		await key("h");
		expect([toggle(page).textContent, ...parts(page)]).toEqual(["Hide legend", true, true, true]);
		await key("H");
		expect(parts(page)).toEqual([false, false, false]);
		// Full screen leaves it as it is. This window has none of its own, so the map fills the page.
		await key("f");
		expect([get(".explorer")!.getAttribute("data-fullscreen"), ...parts(page)]).toEqual(["filled", false, false, false]);
		await key("h");
		expect(parts(page)).toEqual([true, true, true]);
	});
});

test("a browser that keeps nothing still hides and shows the legend", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		await page.waitFor(() => page.get(".explorer-caption"));
		const { prototype } = page.window.Storage, { setItem } = prototype;
		prototype.setItem = () => { throw new Error("refused"); };
		try {
			await page.key("h");
			expect(parts(page)).toEqual([false, false, false]);
		} finally { prototype.setItem = setItem; }
	});
});

test("the legend folds to its title and colors, and leads to its explanation in the help", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		const { get, click, waitFor, window } = page;
		await waitFor(() => get(".explorer-legend")?.textContent?.includes("One systemPopulated"));
		const fold = get<HTMLButtonElement>(".explorer-legend > button")!, keys = document.getElementById(fold.getAttribute("aria-controls")!)!;
		expect([fold.textContent, fold.getAttribute("aria-expanded"), keys.hidden]).toEqual(["Known systems", "true", false]);
		await act(async () => fold.focus());
		await click(fold);
		expect([fold.getAttribute("aria-expanded"), keys.hidden, !!get(".explorer-legend .density-ramp")]).toEqual(["false", true, true]);
		expect(document.activeElement === fold).toBe(true);
		expect(window.localStorage.getItem("eddington.explorer.legendFolded")).toBe("true");
		await click(fold);
		expect(keys.hidden).toBe(false);

		const more = get<HTMLButtonElement>('[aria-label="Explain the legend"]')!;
		await click(more);
		expect(more.getAttribute("aria-expanded")).toBe("true");
		// It comes first there, and has the focus.
		expect(document.activeElement!.textContent).toBe("Legend");
		expect(get(".explorer-help h3")!.textContent).toBe("Legend");
		expect(get(".explorer-help-legend")!.textContent).toContain("The haze is systems too many to tell apart");
		await click(get('[aria-label="Close map help"]')!);
		expect(document.activeElement === more).toBe(true);
	});
});

test("loading and trouble stay on the map while everything else is hidden", async () => {
	const held = Promise.withResolvers<Response>();
	await explorer(near, { explorer: tiles(), tile: () => held.promise }, async page => {
		await page.waitFor(() => page.get(".explorer-loading"));
		await page.key("h");
		expect([page.get(".explorer-status")!.textContent, ...parts(page)]).toEqual(["Loading more detail…", false, false, false]);
		await act(async () => held.resolve(new Response(new Uint8Array(8))));
		await page.waitFor(() => page.get(".explorer-tile-notice")?.textContent === "Some of the map could not be loaded, so parts of it lack detail.");
		expect(page.get(".explorer-loading")).toBeNull();
	});
	await explorer("/explorer", { explorer: { status: "not_built" } }, async page => {
		await page.waitFor(() => page.get(".explorer-notice"));
		await page.key("h");
		expect(page.get(".explorer-notice")!.textContent).toStartWith("The detailed map is not ready yet.");
	});
});

test("people without the button of a wide window reach the switch and the legend in the options", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		const { all, click, get, waitFor } = page;
		await waitFor(() => get(".explorer-caption"));
		const choice = (name: string) => all(".explorer-toolbar button").find(button => button.textContent === name)!;
		expect(choice("Scale and position").getAttribute("aria-pressed")).toBe("true");
		await click(choice("Scale and position"));
		expect([choice("Scale and position").getAttribute("aria-pressed"), ...parts(page)]).toEqual(["false", false, false, false]);
		await click(choice("Legend"));
		expect(document.activeElement!.textContent).toBe("Legend");
	});
});

test("a drag that starts on the map selects no text, and one that starts in a panel does", async () => {
	const name = "Velloran Reach", directory = (url: URL) => url.pathname.endsWith("/1001")
		? Response.json({ address: "1001", name, position_ly: [100, 10.25, 200], bodies: [], stations: [] }) : Response.json({ systems: [], search_complete: true });
	await explorer(`${near}&system=1001`, { explorer: tiles(), directory }, async ({ get, window, dispatch, waitFor }) => {
		await waitFor(() => get(".system-panel h2")?.textContent === name);
		const pointer = (target: EventTarget, type: string) => dispatch(target, new window.PointerEvent(type, { bubbles: true, pointerId: 9, pointerType: "mouse", button: 0 }));
		/** Whether the browser may begin a selection in the panel. */
		const selects = async () => {
			const event = new window.Event("selectstart", { bubbles: true, cancelable: true });
			await dispatch(get(".system-facts dd")!, event);
			return !event.defaultPrevented;
		};
		for (const start of [".explorer-map", ".explorer-legend > button", ".explorer-toolbar", ".explorer-status"]) {
			await pointer(get(start)!, "pointerdown");
			expect([start, await selects()]).toEqual([start, false]);
			await pointer(document.body, "pointerup");
			expect(await selects()).toBe(true);
		}
		for (const start of [".system-facts dd", ".explorer-toolbar input"]) {
			await pointer(get(start)!, "pointerdown");
			expect([start, await selects()]).toEqual([start, true]);
			await pointer(document.body, "pointerup");
		}
		// The end of a press can get lost. The next one then starts afresh.
		await pointer(get(".explorer-map")!, "pointerdown");
		await pointer(get(".system-facts dd")!, "pointerdown");
		expect(await selects()).toBe(true);
	});
});

test("the inspector copies the name and the coordinates, and says when the browser refuses", async () => {
	const directory = () => Response.json({ address: "1001", name: "Velloran Reach", position_ly: [1100.5, -10.25, 200], bodies: [], stations: [] });
	const copied: string[] = [], before = Object.getOwnPropertyDescriptor(globalThis, "navigator")!;
	let refuses = false;
	Object.defineProperty(globalThis, "navigator", { configurable: true, value: { userAgent: "test", clipboard: { writeText: async (text: string) => {
		if (refuses) throw new Error("refused");
		copied.push(text);
	} } } });
	try {
		await explorer(`${near}&system=1001`, { explorer: tiles(), directory }, async ({ get, click, search, waitFor }) => {
			await waitFor(() => get('[aria-label="Copy Velloran Reach"]'));
			await waitFor(() => search().t !== undefined);
			const view = JSON.stringify(search());
			const name = get<HTMLButtonElement>('.system-panel [aria-label="Copy Velloran Reach"]')!, place = get<HTMLButtonElement>('[aria-label="Copy coordinates as X / Y / Z"]')!;
			await act(async () => name.focus());
			await click(name);
			await click(place);
			expect(copied).toEqual(["Velloran Reach", "1100.5 / -10.25 / 200"]);
			expect([name, place].map(button => button.querySelector("[role=status]")!.textContent)).toEqual(["Copied", "Copied"]);
			refuses = true;
			await click(name);
			expect(name.querySelector("[role=status]")!.textContent).toBe("Your browser did not allow copying");
			// The panel, the view and the focus stay.
			expect([!!get(".system-panel"), JSON.stringify(search()), document.activeElement === name]).toEqual([true, view, true]);
		});
	} finally { Object.defineProperty(globalThis, "navigator", before); }
});
