import { expect, test } from "bun:test";
import { act } from "react";
import "./parts";
import { buildPyramid } from "./explorer-fixtures";
import { explorer, fixtureSystems, type Explorer } from "./explorer-page";

const tiles = (): Explorer => ({ status: "available", pyramid: buildPyramid(fixtureSystems) });
const near = "/explorer?m=2d&t=100,10,200&d=100&yaw=0&pitch=45";
type Fixture = Parameters<Parameters<typeof explorer>[2]>[0];
const reach = { address: "1001", name: "Velloran Reach", position_ly: [100, 10.25, 200] };
const directory = (url: URL) => url.pathname.endsWith("/1001") ? Response.json({ ...reach, bodies: [], stations: [] })
	: url.searchParams.has("q") ? Response.json({ systems: [{ ...reach, updated_at: null }], search_complete: true }) : Response.json({ error: "missing_query" }, { status: 400 });

const hidden = ({ get }: Fixture) => get(".explorer")!.hasAttribute("data-clear");
const choice = ({ all }: Fixture, name: string) => all(".explorer-toolbar button").find(button => button.textContent === name) as HTMLButtonElement;
const press = ({ dispatch, window }: Fixture, key: string, target: EventTarget = document.activeElement ?? document.body, more = {}) =>
	dispatch(target, new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more }));
const toggle = (page: Fixture, target?: EventTarget) => press(page, "H", target, { shiftKey: true });
const popup = ({ get }: Fixture) => get<HTMLDialogElement>("dialog");

test("Shift+H hides and shows the toolbar and the header, apart from the legend, and the browser remembers it", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		const { get, all, key, waitFor, window, router, search } = page;
		await waitFor(() => get(".explorer-caption"));
		const options = choice(page, "Options"), before = JSON.stringify(search());
		// It works from anywhere on the page. The button that stays is the same one.
		await toggle(page, document.body);
		expect([hidden(page), choice(page, "Options") === options, !!get(".explorer-toolbar [role=combobox]"), !!get(".explorer-legend")]).toEqual([true, true, false, true]);
		expect(window.localStorage.getItem("eddington.explorer.toolbar")).toBe("false");
		await key("h");
		expect([hidden(page), !!get(".explorer-legend"), !!get(".explorer-position")]).toEqual([true, false, false]);
		await toggle(page);
		expect([hidden(page), !!get(".explorer-legend")]).toEqual([false, false]);
		// Caps Lock is not Shift.
		await key("H");
		expect([hidden(page), !!get(".explorer-legend")]).toEqual([false, true]);
		await toggle(page);
		expect(JSON.stringify(search())).toBe(before);

		// Other pages have their header, and the map is as it was left.
		await act(async () => { await router.navigate({ to: "/account" }); });
		await waitFor(() => !get(".explorer"));
		expect(get("[data-clear]")).toBeNull();
		await act(async () => { await router.navigate({ to: "/explorer" }); });
		await waitFor(() => get(".explorer-map"));
		expect([hidden(page), choice(page, "Options").getAttribute("aria-label")]).toEqual([true, "Map options"]);
		// The Tab key comes to it first, and no notice is needed again.
		expect(all(".explorer button, .explorer a, .explorer input, .explorer [tabindex]")[0] === choice(page, "Options")).toBe(true);
		expect(get(".explorer-toolbar-notice")).toBeNull();
		// Full screen is something else.
		await key("f");
		expect([get(".explorer")!.getAttribute("data-fullscreen"), hidden(page)]).toEqual(["filled", true]);
		await key("f");
		expect([get(".explorer")!.getAttribute("data-fullscreen"), hidden(page)]).toEqual(["none", true]);
	});
});

test("only the first time, a notice says how the toolbar comes back", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		const notice = () => page.get(".explorer-notices")!.textContent;
		await page.waitFor(() => page.get(".explorer-caption"));
		await toggle(page);
		expect(notice()).toBe("The toolbar is hidden. The button at the top right brings it back, and so does Shift+H.");
		// It is a new part of the live region that was there before.
		expect(page.all("[role=status] .explorer-toolbar-notice").length).toBe(1);
		await page.click(page.get(".explorer-toolbar-notice")!);
		expect([hidden(page), notice()]).toEqual([true, ""]);
		await toggle(page);
		expect(notice()).toBe("");
		await toggle(page);
		expect([hidden(page), notice()]).toEqual([true, ""]);
	});
});

test("while the toolbar is hidden, the options have what was in it", async () => {
	await explorer(near, { explorer: tiles(), directory }, async page => {
		const { get, all, click, waitFor } = page;
		await waitFor(() => get(".explorer-caption") && get(".explorer-toolbar [role=combobox]"));
		const options = choice(page, "Options");
		await click(options);
		await click(choice(page, "Hide toolbar"));
		expect([hidden(page), document.activeElement === options, options.getAttribute("aria-expanded")]).toEqual([true, true, "false"]);
		await click(options);
		expect(all(".explorer-toolbar button")[1]!.textContent).toBe("Show toolbar");
		expect(all(".explorer-toolbar a").map(link => [link.textContent, link.getAttribute("href")])).toEqual([["Search", "/search"], ["Commander", "/commander"]]);
		expect(all(".explorer-toolbar summary").map(node => node.textContent)).toEqual(["Color byRealistic", "Fly to"]);
		await click(choice(page, "3D"));
		await click(choice(page, "Density"));
		expect([choice(page, "3D").getAttribute("aria-pressed"), choice(page, "Density").getAttribute("aria-pressed")]).toEqual(["true", "true"]);
		await click(choice(page, "Legend and scale"));
		expect([hidden(page), !!get(".explorer-legend")]).toEqual([true, false]);
		await click(choice(page, "Show toolbar"));
		expect([hidden(page), document.activeElement === options, !!get(".explorer-toolbar [role=combobox]"), !!choice(page, "Legend and scale")]).toEqual([false, true, true, false]);
		// What had the focus goes away with the toolbar.
		await act(async () => get<HTMLElement>('[aria-label^="Color by:"]')!.focus());
		await toggle(page);
		expect([hidden(page), document.activeElement === options]).toEqual([true, true]);
	});
});

test("a slash searches over the map while the toolbar is hidden", async () => {
	await explorer(near, { explorer: tiles(), directory }, async page => {
		const { get, all, click, waitFor, dispatch, window, search } = page;
		const map = get<HTMLElement>(".explorer-map")!, onMap = () => document.activeElement === map;
		await waitFor(() => get(".explorer-toolbar [role=combobox]"));
		await press(page, "/", document.body);
		expect([popup(page), document.activeElement === get(".explorer-toolbar [role=combobox]")]).toEqual([null, true]);
		// In a field these are letters.
		await toggle(page);
		expect(hidden(page)).toBe(false);
		await act(async () => map.focus());
		await toggle(page);

		const type = async (text: string) => act(async () => {
			const input = get<HTMLInputElement>("dialog input")!;
			Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, "value")!.set!.call(input, text);
			input.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
		});
		await press(page, "/");
		expect([popup(page)!.open, document.activeElement === get("dialog input")]).toEqual([true, true]);
		await type("vel");
		await waitFor(() => get("dialog [role=option]"));
		// One press closes all of it.
		await press(page, "Escape");
		expect([popup(page), onMap(), search().system]).toEqual([null, true, undefined]);

		await act(async () => map.blur());
		await press(page, "/", document.body);
		// Typing a capital there is not the key for the toolbar.
		await toggle(page, get("dialog input")!);
		expect([popup(page)?.open, hidden(page)]).toEqual([true, true]);
		// The filters have their own fields and buttons, and the map takes none of their keys.
		const filters = get("dialog .find-filters")!;
		await click(filters);
		await waitFor(() => get("dialog .find-category select"));
		await press(page, "f", filters);
		await press(page, "h", filters);
		await toggle(page, filters);
		expect([get(".explorer")!.getAttribute("data-fullscreen"), !!get(".explorer-legend"), hidden(page)]).toEqual(["none", true, true]);
		await click(popup(page)!);
		expect([popup(page), onMap()]).toEqual([null, true]);

		await click(choice(page, "Options"));
		await click(choice(page, "Quick search"));
		await type("vel");
		await waitFor(() => all("dialog [role=option]").length === 1);
		await press(page, "Enter");
		await waitFor(() => get(".system-panel h2")?.textContent === reach.name);
		expect([popup(page), onMap(), search().system, hidden(page)]).toEqual([null, true, "1001", true]);
		// Nothing is left behind that would take the next press.
		await dispatch(document.body, new window.PointerEvent("pointerdown", { bubbles: true }));
		await press(page, "Escape");
		expect(search().system).toBeUndefined();
	});
});

test("without a system directory there is nothing to search", async () => {
	await explorer(near, { explorer: tiles(), directory: () => new Response(null, { status: 404 }) }, async page => {
		await page.waitFor(() => page.get(".explorer-caption"));
		await toggle(page);
		await press(page, "/");
		expect([popup(page), !!choice(page, "Quick search")]).toEqual([null, false]);
	});
});

test("inside a system, Shift+H works and the slash does not search the map behind it", async () => {
	await explorer(`${near}&system=1001&view=map`, { explorer: tiles(), directory }, async page => {
		await page.waitFor(() => page.get(".explorer")!.getAttribute("data-orrery") === "open");
		await toggle(page);
		expect(hidden(page)).toBe(true);
		await press(page, "/");
		expect(popup(page)).toBeNull();
	});
});
