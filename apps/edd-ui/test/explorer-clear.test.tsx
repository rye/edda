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
const toggle = (page: Fixture, target?: EventTarget, more = {}) => press(page, "H", target, { shiftKey: true, ...more });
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
		// A key that is held down is one press.
		await toggle(page, document.body, { repeat: true });
		await press(page, "h", get(".explorer-map")!, { repeat: true });
		// With another key it is a shortcut of the browser or the system.
		for (const other of ["ctrlKey", "altKey", "metaKey"]) {
			await toggle(page, document.body, { [other]: true });
			expect([other, hidden(page)]).toEqual([other, false]);
		}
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
		const map = page.get<HTMLElement>(".explorer-map")!;
		await page.waitFor(() => page.get(".explorer-caption"));
		await toggle(page);
		expect(notice()).toBe("The button at the top right shows the toolbar again, as does Shift+H.");
		// It is a new part of the live region that was there before.
		expect(page.all("[role=status] .explorer-toolbar-notice").length).toBe(1);
		const close = page.get<HTMLButtonElement>(".explorer-toolbar-notice button")!;
		expect([close.type, close.getAttribute("aria-label")]).toEqual(["button", "Close this notice"]);
		await act(async () => close.focus());
		await page.click(close);
		expect([hidden(page), notice(), document.activeElement === map]).toEqual([true, "", true]);
		await toggle(page);
		expect(notice()).toBe("");
		await toggle(page);
		expect([hidden(page), notice()]).toEqual([true, ""]);
	});
});

test("the notice about the toolbar goes by itself after 15 seconds", async () => {
	await explorer(near, { explorer: tiles() }, async page => {
		await page.waitFor(() => page.get(".explorer-caption"));
		const { window } = page, wait = window.setTimeout.bind(window), waiting: (() => void)[] = [];
		window.setTimeout = ((run: () => void, ms: number) => ms === 15_000 ? (waiting.push(run), 0) : wait(run, ms)) as never;
		await toggle(page);
		expect([!!page.get(".explorer-toolbar-notice"), waiting.length]).toEqual([true, 1]);
		// The keyboard can be on its button, and must not lose its place.
		await act(async () => page.get<HTMLElement>(".explorer-toolbar-notice button")!.focus());
		await act(async () => waiting[0]!());
		expect([!!page.get(".explorer-toolbar-notice"), hidden(page), document.activeElement === page.get(".explorer-map")]).toEqual([false, true, true]);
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
		expect(all(".explorer-toolbar a").map(link => [link.textContent, link.getAttribute("href")])).toEqual([["Search", "/search"], ["Bookmarks", "/bookmarks"], ["Commander", "/commander"]]);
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
		// The header stays in the page, and only the style sheet hides it.
		await toggle(page);
		const link = document.querySelector<HTMLElement>("header a")!;
		link.checkVisibility = () => !hidden(page);
		await act(async () => link.focus());
		await toggle(page);
		expect([hidden(page), document.activeElement === options, options.title]).toEqual([true, true, "Map options"]);
	});
});

test("a slash searches over the map while the toolbar is hidden", async () => {
	await explorer(near, { explorer: tiles(), directory }, async page => {
		const { get, all, click, waitFor, dispatch, window, search } = page;
		const map = get<HTMLElement>(".explorer-map")!, onMap = () => document.activeElement === map;
		await waitFor(() => get(".explorer-toolbar [role=combobox]"));
		await press(page, "/", document.body);
		expect([!!popup(page), document.activeElement === get(".explorer-toolbar [role=combobox]")]).toEqual([false, true]);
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
		// Only a modal dialog keeps the rest of the page out of reach, and shows above a map in full screen.
		const { prototype } = window.HTMLDialogElement, { showModal } = prototype;
		let modal = 0;
		prototype.showModal = function () { modal++; showModal.call(this); };
		await press(page, "/");
		prototype.showModal = showModal;
		expect(modal).toBe(1);
		expect([popup(page)!.open, document.activeElement === get("dialog input")]).toEqual([true, true]);
		await type("vel");
		await waitFor(() => get("dialog [role=option]"));
		// One press closes all of it.
		await press(page, "Escape");
		expect([!!popup(page), onMap(), search().system]).toEqual([false, true, undefined]);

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
		// The keys for the search go back to its field, and the browser gets neither.
		for (const [key, more] of [["/", {}], ["k", { ctrlKey: true }], ["k", { metaKey: true }]] as const) {
			await act(async () => (filters as HTMLElement).focus());
			const event = new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...more });
			await dispatch(filters, event);
			expect([key, event.defaultPrevented, document.activeElement === get("dialog .system-search-field input"), all("dialog").length]).toEqual([key, true, true, 1]);
		}
		// Selecting text can end outside of the field, and the click is then one on the dialog.
		const down = (target: Element) => dispatch(target, new window.PointerEvent("pointerdown", { bubbles: true }));
		await type("vel");
		await down(get("dialog input")!);
		await click(popup(page)!);
		expect(get<HTMLInputElement>("dialog input")?.value).toBe("vel");
		await down(popup(page)!);
		await click(popup(page)!);
		expect([!!popup(page), onMap()]).toEqual([false, true]);

		// The browser has other ways to close a dialog, such as the back gesture of a phone.
		for (const more of [{ ctrlKey: true }, { metaKey: true }]) {
			await press(page, "k", document.body, more);
			expect(popup(page)?.open).toBe(true);
			const cancel = new window.Event("cancel", { cancelable: true });
			await dispatch(popup(page)!, cancel);
			expect([cancel.defaultPrevented, !!popup(page), onMap()]).toEqual([true, false, true]);
		}

		await click(choice(page, "Options"));
		await click(choice(page, "Quick search"));
		await type("vel");
		await waitFor(() => all("dialog [role=option]").length === 1);
		await press(page, "Enter");
		await waitFor(() => get(".system-panel h2")?.textContent === reach.name);
		expect([!!popup(page), onMap(), search().system, hidden(page)]).toEqual([false, true, "1001", true]);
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
		expect([!!popup(page), !!choice(page, "Quick search")]).toEqual([false, false]);
	});
});

test("inside a system, Shift+H works and the slash does not search the map behind it", async () => {
	await explorer(`${near}&system=1001&view=map`, { explorer: tiles(), directory }, async page => {
		await page.waitFor(() => page.get(".explorer")!.getAttribute("data-orrery") === "open");
		const { get, waitFor, window } = page, notice = () => get(".explorer-toolbar-notice");
		const link = document.querySelector<HTMLElement>("header a")!;
		link.checkVisibility = () => !hidden(page);
		await act(async () => link.focus());
		await toggle(page);
		// The options button is behind the system, so the system gets the focus.
		expect([hidden(page), !!document.activeElement?.closest(".orr")]).toEqual([true, true]);
		await press(page, "/");
		expect(!!popup(page)).toBe(false);
		// Nobody can see the notice there. It comes with the map.
		expect([!!notice(), window.localStorage.getItem("eddington.explorer.toolbarNotice")]).toEqual([false, null]);
		await press(page, "Escape");
		await waitFor(() => !get(".explorer")!.hasAttribute("data-orrery"));
		expect([!!notice(), window.localStorage.getItem("eddington.explorer.toolbarNotice")]).toEqual([true, "true"]);
	});
});
