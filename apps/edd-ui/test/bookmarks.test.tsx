// Bookmarks: the list and its changes, the button wherever a place appears, the library, the search bar and the map.
import { notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { bookmarkServer, manyBookmarks, someBookmarks } from "../preview/bookmarks";
import { answerPlace } from "../preview/places";
import { answerSearch } from "../preview/search";
import { answered, bodyPlace, browserKey, edited, isBlank, isStale, pageOf, plain, readTags, stationPlace, systemPlace, type Bookmark } from "../src/next/bookmarks/api";
import { bookmarkMarks, drawBookmarks, nameBookmarks } from "../src/next/bookmarks/map";
import { projection } from "../src/next/explorer/camera";
import { patience } from "../src/next/private-reads";
import { dashboardRouter } from "../src/next/shell";

patience.wait = 1;
type Answer = { status: number; body: unknown } | undefined;
interface Asked { path: string; method: string; body: Record<string, unknown>; init: RequestInit }
interface Page {
	document: Document; storage: Storage; router: ReturnType<typeof dashboardRouter>; asked: Asked[];
	all: (selector: string) => HTMLElement[]; find: (selector: string, text?: string) => HTMLElement;
	click: (selector: string, text?: string) => Promise<void>; type: (selector: string, value: string) => Promise<void>;
	waitFor: (condition: () => unknown) => Promise<void>;
}
const reads = (asked: Asked[]) => asked.filter(({ path, method }) => path === "/v1/dashboard/bookmarks" && method === "GET");
const changes = (asked: Asked[]) => asked.filter(({ path, method }) => path.includes("/bookmarks") && method !== "GET");

async function open(path: string, scenario: (page: Page) => Promise<void>, answer: (asked: Asked) => Answer | Promise<Answer> = bookmarksOf(),
	/** The account that is signed in, if there are accounts. */ whoIs?: () => string) {
	const window = new Window({ url: `http://fixture.test${path}` });
	window.HTMLCanvasElement.prototype.getContext = () => null;
	const asked: Asked[] = [];
	const globals = {
		window, document: window.document, localStorage: window.localStorage, location: window.location, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (target: string, init: RequestInit = {}) => {
			const url = new URL(target, "http://fixture.test");
			if (url.pathname === "/dashboard/session") return Response.json({ trusted_devices: !whoIs, accounts: Boolean(whoIs) });
			if (url.pathname === "/v1/account" && whoIs) return Response.json({ account: { id: whoIs(), email: "one@example.com", name: `Tester ${whoIs()}`, is_admin: false }, can: {}, session: whoIs(), recently_verified: true, sends_mail: false, passkeys: [], sessions: [] });
			const one = { path: url.pathname, method: init.method ?? "GET", body: init.body ? JSON.parse(String(init.body)) : {}, init };
			asked.push(one);
			// The directory refuses this before it looks for anything, so there is one.
			if (url.pathname === "/v1/galaxy/systems") return url.searchParams.size ? Response.json({ systems: [], search_complete: true }) : Response.json({ error: "missing_query" }, { status: 400 });
			const found = await answer(one) ?? answerPlace(one.path, url.searchParams, one.body) ?? answerSearch(one.path, one.body);
			return found ? Response.json(found.body, { status: found.status }) : new Response(null, { status: 404 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [path] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	// The message in the corner is outside of the page's own element.
	const all = (selector: string) => [...document.querySelectorAll<HTMLElement>(selector)];
	const find = (selector: string, text?: string) => {
		const found = all(selector).find(element => text === undefined || (element.getAttribute("aria-label") ?? element.textContent)?.startsWith(text));
		if (!found) throw new Error(`There is no ${selector} with ${text}`);
		return found;
	};
	const waitFor = async (condition: () => unknown) => {
		for (let attempt = 0; attempt < 150 && !condition(); attempt++) await act(async () => { await Bun.sleep(5); });
		expect(Boolean(condition())).toBe(true);
	};
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		await scenario({
			document, storage: window.localStorage as unknown as Storage, router, asked, all, find, waitFor,
			click: (selector, text) => act(async () => find(selector, text).click()),
			type: (selector, value) => act(async () => {
				const field = find(selector);
				Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value")!.set!.call(field, value);
				field.dispatchEvent(new window.Event("input", { bubbles: true }) as unknown as Event);
			}),
		});
	} finally {
		await act(async () => root.unmount());
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) descriptor ? Object.defineProperty(globalThis, key, descriptor) : Reflect.deleteProperty(globalThis, key);
		await window.happyDOM.close();
	}
}
/** A server with these bookmarks. */
function bookmarksOf(first?: readonly Bookmark[], most?: number) {
	const server = bookmarkServer(first, most);
	return ({ path, method, body }: Asked) => server(path, method, body);
}
const titles = ({ all }: Page) => all("article h3").map(({ textContent }) => textContent);
const said = ({ all }: Page) => all("body > [role=status] > span").map(({ textContent }) => textContent)[0];

test("a place has one key, and keeps what was known of it", () => {
	const system = { address: "18446744073709551615", name: "Test", position: [1, 2, 3] };
	expect(systemPlace(system)).toEqual({ place: "system-18446744073709551615", name: "Test", system_address: "18446744073709551615", system_name: "Test", position: [1, 2, 3] });
	expect(bodyPlace(system, 4)).toMatchObject({ place: "body-18446744073709551615-4", name: "Test, body 4" });
	expect(stationPlace("12", "Port")).toEqual({ place: "station-12", name: "Port", system_address: null, system_name: null, position: null });
	// A position with a part missing is none.
	expect(systemPlace({ address: "1", position: [1, null, 3] })).toMatchObject({ name: "System 1", position: null });
	expect(pageOf(bodyPlace(system, 4))).toEqual({ to: "/system/$address", params: { address: "18446744073709551615" }, search: { tab: "bodies" } });
	expect(pageOf(stationPlace("12", "Port"))).toEqual({ to: "/station/$id", params: { id: "12" } });
});

test("the page's own edits do what the API does", () => {
	expect(readTags(" Farm, farm ,, Raw materials ")).toEqual(["Farm", "Raw materials"]);
	const [field, home] = someBookmarks.slice(-2) as [Bookmark, Bookmark];
	// One that is there already keeps its note.
	expect(edited([home], { add: [{ ...home, note: "" }] })).toEqual([home]);
	expect(edited([home], { add: [field] }).map(({ place }) => place)).toEqual([field.place, home.place]);
	const [changed, other] = edited([field, home], { change: { places: [field.place], note: "New", add_tags: ["FARM", "Near"], remove_tags: ["raw materials"] } });
	expect(changed).toEqual({ ...field, note: "New", tags: ["Farm", "Near"] });
	expect(other).toBe(home);
	expect(edited([field, home], { remove: [home.place] })).toEqual([field]);
	// Text that nobody could see is no title or tag.
	expect([isBlank(" \u200b\u2060\ufeff"), isBlank("\u200bA"), plain("\tTwo\twords \n"), readTags("\u200d, a\tb")]).toEqual([true, false, "Two words", ["a b"]] as never);
});

test("the list takes over what the API answers", () => {
	const [field, home] = someBookmarks.slice(-2) as [Bookmark, Bookmark], theirs = { ...home, note: "Theirs" };
	expect(answered([field], { add: [home] }, [theirs])).toEqual([field, theirs]);
	expect(answered([field, home], { change: { places: [field.place, home.place], color: "red" } }, [theirs])).toEqual([theirs]);
	expect(answered([field, home], { remove: [field.place] }, [])).toEqual([home]);
	const change = { places: [home.place], note: "Mine" };
	expect([change, { ...change, was: { note: "Before" } }, { ...change, was: { note: "Theirs" } }, { ...change, note: "Theirs", was: { note: "Before" } }].map(one => isStale(theirs, one))).toEqual([false, true, false, false]);
});

const path = "/v1/dashboard/bookmarks";
/** A server that other devices use too. `elsewhere` is what one of them does. */
function shared(first?: readonly Bookmark[]) {
	const server = bookmarkServer(first), failing = { method: "", status: 503 };
	const answer = ({ path, method, body }: Asked): Answer => path.startsWith("/v1/dashboard/bookmarks") && method === failing.method ? { status: failing.status, body: {} }
		: JSON.stringify(body).length > 1 << 20 ? { status: 413, body: {} } : server(path, method, body);
	return { answer, failing, elsewhere: (method: string, body: object, end = "") => server(path + end, method, { account: "1", ...body }), list: () => (server(path)!.body as { bookmarks: Bookmark[] }).bookmarks };
}
const form = "form[aria-label^=Edit]";
const editField = async (page: Page) => {
	await page.waitFor(() => titles(page).length === 5);
	await page.click("article button", "Edit Selenium field");
	await page.waitFor(() => page.all(form).length === 1);
};
const field = "body-7207301546801-7";

test("whoever signs in with another tab never sees or gets the bookmarks of the one before", async () => {
	const first = shared(), second = bookmarkServer([], 1000, "2");
	let who = "1";
	const answer = (asked: Asked): Answer => who === "1" ? first.answer(asked) : second(asked.path, asked.method, asked.body);
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 5);
		await page.click("article [aria-pressed]", "Bookmark Velloran Reach");
		await page.waitFor(() => first.list().length === 4);
		who = "2";
		await page.click("body > [role=status] button", "Undo");
		await page.waitFor(() => page.find("main").textContent!.includes("No bookmarks yet"));
		expect(changes(page.asked).at(-1)!.body).toMatchObject({ account: "1", bookmarks: [{ title: "Home" }] });
		expect(second(path)!.body).toMatchObject({ bookmarks: [] });
		expect(page.document.body.textContent).not.toContain("Home”");
	}, answer, () => who);
	// The session changes between the read of the account and that of the list.
	who = "1";
	let asks = 0;
	await open("/bookmarks", async page => {
		await page.waitFor(() => page.find("main").textContent!.includes("No bookmarks yet"));
		expect(asks).toBe(2);
	}, asked => { if (asked.path === path) { who = "2"; asks++; } return answer(asked); }, () => who);
});

test("an edit sends only what somebody changed, and keeps what another device did", async () => {
	const { answer, elsewhere, list } = shared();
	await open("/bookmarks", async page => {
		await editField(page);
		elsewhere("PATCH", { places: [field], note: "From the phone", add_tags: ["Phone"] });
		await page.click(`${form} input[value=red]`);
		await page.type(`${form} [aria-describedby]:not(textarea)`, "Farm, Near");
		await page.click(`${form} button`, "Save");
		await page.waitFor(() => page.all(form).length === 0);
		expect(changes(page.asked)[0]!.body).toEqual({ account: "1", places: [field], color: "red", was: { color: "yellow" }, add_tags: ["Near"], remove_tags: ["Raw materials"] });
		expect(list().find(({ place }) => place === field)).toMatchObject({ note: "From the phone", color: "red", tags: ["Farm", "Phone", "Near"] });
		expect(page.find("article[aria-label='Selenium field']").textContent).toContain("From the phone");
		// Nothing was typed, so there is nothing to send.
		await page.click("article button", "Edit Selenium field");
		await page.waitFor(() => page.all(form).length === 1);
		await page.click(`${form} button`, "Save");
		await page.waitFor(() => page.all(form).length === 0);
		expect(changes(page.asked)).toHaveLength(1);
	}, answer);
});

test("two notes for one bookmark are both shown, and its owner chooses", async () => {
	for (const [button, note] of [["Keep mine", "Mine"], ["Use that", "Theirs"]] as const) {
		const { answer, elsewhere, list } = shared();
		await open("/bookmarks", async page => {
			await editField(page);
			await page.type(`${form} textarea`, "Mine");
			await page.type(`${form} input`, "Crater");
			elsewhere("PATCH", { places: [field], note: "Theirs" });
			await page.click(`${form} button`, "Save");
			await page.waitFor(() => page.all(`${form} [role=alert]`).length === 1);
			expect(page.find(`${form} [role=alert]`).textContent).toContain("“Theirs”");
			expect((page.find(`${form} textarea`) as HTMLTextAreaElement).value).toBe("Mine");
			// It asks first.
			await page.click(`${form} button`, "Save");
			expect(changes(page.asked)).toHaveLength(1);
			await page.click(`${form} button`, button);
			await page.click(`${form} button`, "Save");
			await page.waitFor(() => page.all(form).length === 0);
			expect(list().find(({ place }) => place === field)).toMatchObject({ title: "Crater", note });
		}, answer);
	}
});

test("a bookmark that another device removed keeps its form, and can be put back", async () => {
	const { answer, elsewhere, list } = shared();
	await open("/bookmarks", async page => {
		await editField(page);
		await page.type(`${form} textarea`, "Long text");
		elsewhere("POST", { places: [field] }, "/remove");
		await page.click(`${form} button`, "Save");
		await page.waitFor(() => page.find(form).textContent!.includes("was removed elsewhere"));
		expect((page.find(`${form} textarea`) as HTMLTextAreaElement).value).toBe("Long text");
		await page.click(`${form} button`, "Save");
		await page.waitFor(() => page.all(form).length === 0);
		expect(list().find(({ place }) => place === field)).toMatchObject({ note: "Long text", tags: ["Raw materials", "Farm"], added_at_unix: someBookmarks[3]!.added_at_unix });
	}, answer);
});

test("an edit that fails is not shown as saved, and nothing typed is lost", async () => {
	const { answer, failing } = shared();
	await open("/bookmarks", async page => {
		await editField(page);
		Object.assign(failing, { method: "PATCH", status: 500 });
		await page.type(`${form} input`, "Crater");
		await page.click(`${form} button`, "Save");
		await page.waitFor(() => said(page)?.startsWith("That was not saved."));
		expect((page.find(`${form} input`) as HTMLInputElement).value).toBe("Crater");
		await page.click(`${form} button`, "Cancel");
		await page.waitFor(() => titles(page).length === 5);
		expect(titles(page)).toContain("Selenium field");
		await page.click("article input[type=checkbox]");
		await page.type('form[aria-label="Selected bookmarks"] input', "Later");
		await page.click("button", "Add tag");
		await page.waitFor(() => changes(page.asked).length === 2);
		await page.waitFor(() => reads(page.asked).length === 3);
		expect((page.find('form[aria-label="Selected bookmarks"] input') as HTMLInputElement).value).toBe("Later");
		expect(page.all("article li").map(({ textContent }) => textContent)).not.toContain("Later");
	}, answer);
});

test("a removal that can't be undone at once can be tried again, with what the server had", async () => {
	const { answer, failing, elsewhere, list } = shared();
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 5);
		elsewhere("PATCH", { places: ["system-7207301546731"], note: "From the phone" });
		await page.click("article [aria-pressed]", "Bookmark Velloran Reach");
		await page.waitFor(() => list().length === 4);
		Object.assign(failing, { method: "POST", status: 500 });
		await page.click("body > [role=status] button", "Undo");
		await page.waitFor(() => said(page)?.startsWith("“Home” is not back yet."));
		// Another message goes before it for a while, but it does not get lost.
		await page.click("article button", "Edit Selenium field");
		await page.click("body > [role=status] button", "Try again");
		await page.waitFor(() => said(page)?.startsWith("“Home” is not back yet.") && changes(page.asked).length === 3);
		failing.method = "";
		await page.click("body > [role=status] button", "Try again");
		await page.waitFor(() => said(page) === "“Home” is back.");
		expect(list().at(-1)).toEqual({ ...someBookmarks.at(-1)!, note: "From the phone" });
		await page.click("body > [role=status] button", "Close");
		expect(said(page)).toBeUndefined();
	}, answer);
});

test("a full library comes back in parts that the API takes", async () => {
	const full = manyBookmarks(1000).map(bookmark => ({ ...bookmark, note: "\u{1f680}".repeat(500) }));
	const { answer, list } = shared(full);
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 100);
		await page.click("article input[type=checkbox]");
		await page.click("button", "Select all 1000");
		await page.click('form[aria-label="Selected bookmarks"] button', "Remove");
		await page.waitFor(() => list().length === 0);
		await page.click("body > [role=status] button", "Undo");
		await page.waitFor(() => said(page) === "1000 bookmarks are back.");
		const sent = changes(page.asked).slice(1);
		expect(sent.length).toBeGreaterThan(1);
		for (const { init } of sent) expect(new TextEncoder().encode(String(init.body)).length).toBeLessThan(1 << 20);
		expect(list()).toHaveLength(1000);
	}, answer);
}, 20_000);

test("the keyboard stays in the list when a card goes", async () => {
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 5);
		const press = async (name: string) => {
			await act(async () => page.find("article [aria-pressed]", name).focus());
			await page.click("article [aria-pressed]", name);
			return page.document.activeElement?.getAttribute("aria-label");
		};
		expect(await press("Bookmark Oshann Drift 2 a")).toBe("Bookmark Velloran Reach");
		// There is none after the last.
		expect(await press("Bookmark Velloran Reach")).toBe("Bookmark Kestrel Yard");
		await page.click("article input[type=checkbox]");
		await page.click("button", "Select all 3");
		await act(async () => page.find('form[aria-label="Selected bookmarks"] button', "Remove").focus());
		await page.click('form[aria-label="Selected bookmarks"] button', "Remove");
		await page.waitFor(() => page.document.activeElement?.textContent === "Open the galaxy map");
	});
});

test("one press keeps a system, a body or a station, and the next takes it out", async () => {
	for (const [path, name, place, position] of [
		["/system/7207301546731", "Velloran Reach", "system-7207301546731", [412.5, -38.25, 1907.75]],
		["/station/3700000001", undefined, "station-3700000001", [412.5, -38.25, 1907.75]],
	] as const) await open(path, async page => {
		await page.waitFor(() => page.all("h1 [aria-pressed]").length === 1);
		const button = page.find("h1 [aria-pressed]");
		expect([button.getAttribute("aria-pressed"), button.title]).toEqual(["false", "Add to your bookmarks"]);
		if (name) expect(button.getAttribute("aria-label")).toBe(`Bookmark ${name}`);
		await page.click("h1 [aria-pressed]");
		await page.waitFor(() => page.find("h1 [aria-pressed]").getAttribute("aria-pressed") === "true");
		await page.waitFor(() => changes(page.asked).length === 1);
		const [{ body, init }] = changes(page.asked) as [Asked];
		expect(body.bookmarks).toMatchObject([{ place, system_address: "7207301546731", position, color: "blue", note: "", tags: [] }]);
		// The API refuses a change that doesn't say where it comes from.
		expect([init.referrerPolicy, init.mode, init.cache]).toEqual(["same-origin", "same-origin", "no-store"]);
		expect(page.find("body > [role=status] a").getAttribute("href")).toBe(`/bookmarks?edit=${place}`);
		await page.click("h1 [aria-pressed]");
		await page.waitFor(() => changes(page.asked).length === 2);
		expect(changes(page.asked)[1]).toMatchObject({ path: "/v1/dashboard/bookmarks/remove", body: { places: [place] } });
		expect(page.find("h1 [aria-pressed]").getAttribute("aria-pressed")).toBe("false");
	}, bookmarksOf([]));
});

test("a body has a button in its row", async () => {
	await open("/system/7207301546731?tab=bodies", async page => {
		await page.waitFor(() => page.all("details [aria-pressed]").length > 2);
		await page.click("details [aria-pressed]");
		await page.waitFor(() => changes(page.asked).length === 1);
		expect((changes(page.asked)[0]!.body.bookmarks as Bookmark[])[0]!.place).toMatch(/^body-7207301546731-\d+$/);
	}, bookmarksOf([]));
});

test("a result can be kept once: a station's row keeps the station, and a system's the system", async () => {
	for (const [query, kind] of [["mode=stations&services=Refuel", "station"], ["mode=systems&min_population=1", "system"], ["mode=exploration", "body"]]) await open(`/search?${query}&system=7207301546731`, async page => {
		await page.waitFor(() => page.all("main [aria-label^=Bookmark]").length > 0);
		await page.click("main [aria-label^=Bookmark]");
		await page.waitFor(() => changes(page.asked).length === 1);
		expect((changes(page.asked)[0]!.body.bookmarks as Bookmark[])[0]!.place).toStartWith(`${kind}-`);
		expect(page.all("main [aria-label^=Bookmark]").length).toBe(page.all("main tbody tr").length);
	}, bookmarksOf([]));
});

test("a system to colonize can be kept from its card, once", async () => {
	await open("/search?mode=colonies", async page => {
		await page.waitFor(() => page.all(".search-card [aria-pressed]").length > 0);
		expect(page.all(".search-card [aria-pressed]").length).toBe(page.all(".search-card").length);
		await page.click(".search-card [aria-pressed]");
		await page.waitFor(() => changes(page.asked).length === 1);
		expect(changes(page.asked)[0]!.body.bookmarks).toMatchObject([{ place: "system-7207301546731", name: "Velloran Reach", position: [412.5, -38.25, 1907.75] }]);
	}, bookmarksOf([]));
});

test("a removed bookmark comes back whole, and with its date", async () => {
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 5);
		expect(titles(page)[4]).toBe("Home");
		await page.click("article [aria-pressed]", "Bookmark Velloran Reach");
		await page.waitFor(() => titles(page).length === 4);
		expect(said(page)).toBe("Removed “Home”.");
		await page.click("body > [role=status] button", "Undo");
		await page.waitFor(() => titles(page).length === 5 && changes(page.asked).length === 2);
		expect(changes(page.asked)[1]!.body.bookmarks).toEqual([someBookmarks.at(-1)]);
		expect(titles(page)[4]).toBe("Home");
	});
});

test("the library finds, sorts and filters", async () => {
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 5);
		await page.type("main input[type=search]", "CRATER");
		expect(titles(page)).toEqual(["Selenium field"]);
		await page.type("main input[type=search]", "tarn");
		expect(titles(page)).toEqual(["Kestrel Yard"]);
		await page.type("main input[type=search]", "nothing like it");
		expect(page.find("main").textContent).toContain("Nothing matches");
		await page.type("main input[type=search]", "");
		await page.click('nav[aria-label="Tags"] a', "Farm");
		await page.waitFor(() => titles(page).length === 2);
		expect(page.router.state.location.search).toEqual({ tag: "farm" } as never);
		expect(page.all("article")[1]!.querySelector('a[href^="/explorer"]')!.getAttribute("href")).toContain("system=7207301546801");
		// Nobody knows where this commander is, so nothing is said about distances.
		expect(page.all("select option").map(({ textContent }) => textContent)).toEqual(["Date added", "Name"]);
	});
	const context = { status: "available", confirmed_location: { system_address: "7207301546731", system_name: "Velloran Reach", star_pos_ly: [412.5, -38.25, 1907.75], observed_at: "2026-06-01T10:00:00Z" } };
	const usual = bookmarksOf();
	await open("/bookmarks", async page => {
		await page.waitFor(() => page.all("select option").length === 3);
		await act(async () => {
			const select = page.find("select") as HTMLSelectElement;
			select.value = "distance";
			select.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("change", { bubbles: true }));
		});
		// The one without a position comes last, and has no distance.
		expect(titles(page)).toEqual(["Home", "Selenium field", "Kestrel Yard", expect.stringContaining("Black hole"), "Friend’s carrier"] as never);
		expect(page.all("article")[0]!.textContent).toContain("0 ly away");
		expect(page.all("article")[4]!.textContent).not.toContain("ly away");
	}, asked => asked.path === "/v1/dashboard/commander/context" ? { status: 200, body: context } : usual(asked));
});

test("a bookmark is changed in place, with the keyboard too", async () => {
	await open("/bookmarks", async page => {
		await page.waitFor(() => titles(page).length === 5);
		await page.click("article button", "Edit Selenium field");
		await page.waitFor(() => page.all("form[aria-label^=Edit]").length === 1);
		expect((page.document.activeElement as HTMLInputElement).value).toBe("Selenium field");
		await page.type("form[aria-label^=Edit] input", " ");
		await page.click("form[aria-label^=Edit] button", "Save");
		expect(page.find("form[aria-label^=Edit]").textContent).toContain("Give it a title.");
		await page.type("form[aria-label^=Edit] input", "Selenium crater");
		await page.type("form[aria-label^=Edit] textarea", "Two sites");
		await page.click("form[aria-label^=Edit] button", "Farm");
		await page.click("form[aria-label^=Edit] button", "Home");
		await page.click("form[aria-label^=Edit] input[value=red]");
		await page.click("form[aria-label^=Edit] button", "Save");
		await page.waitFor(() => changes(page.asked).length === 1);
		expect(changes(page.asked)[0]).toMatchObject({ method: "PATCH", body: {
			places: ["body-7207301546801-7"], title: "Selenium crater", note: "Two sites", color: "red", add_tags: ["Home"], remove_tags: ["Farm"],
		} });
		await page.waitFor(() => titles(page).includes("Selenium crater"));
		await page.waitFor(() => page.document.activeElement?.getAttribute("aria-label") === "Edit Selenium crater");
		await page.click("article button", "Edit Home");
		await page.waitFor(() => page.all("form[aria-label^=Edit]").length === 1);
		await act(async () => { page.document.activeElement!.dispatchEvent(new (window as unknown as { KeyboardEvent: typeof KeyboardEvent }).KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true })); });
		await page.waitFor(() => page.all("form[aria-label^=Edit]").length === 0);
		expect(changes(page.asked)).toHaveLength(1);
	});
});

test("several get a tag or go at once", async () => {
	await open("/bookmarks?tag=farm", async page => {
		await page.waitFor(() => titles(page).length === 2);
		await page.click("article input[type=checkbox]");
		await page.click("button", "Select all 2");
		await page.type('form[aria-label="Selected bookmarks"] input', "x".repeat(33));
		await page.click("button", "Add tag");
		expect(page.find('form[aria-label="Selected bookmarks"]').textContent).toContain("A tag can have 32 letters.");
		expect(changes(page.asked)).toHaveLength(0);
		await page.type('form[aria-label="Selected bookmarks"] input', "Later, near");
		await page.click("button", "Add tag");
		await page.waitFor(() => changes(page.asked).length === 1);
		expect(changes(page.asked)[0]!.body).toEqual({ account: "1", places: ["station-3700000004", "body-7207301546801-7"], add_tags: ["Later", "near"] });
		await page.click('form[aria-label="Selected bookmarks"] button', "Remove");
		await page.waitFor(() => changes(page.asked).length === 2);
		expect(said(page)).toBe("Removed 2 bookmarks.");
		await page.waitFor(() => page.all("main h2").some(({ textContent }) => textContent === "3 bookmarks"));
	});
});

test("what the server refuses is taken back and explained", async () => {
	await open("/system/7207301546731", async page => {
		await page.waitFor(() => page.all("h1 [aria-pressed]").length === 1);
		await page.click("h1 [aria-pressed]");
		await page.waitFor(() => said(page)?.startsWith("That was not saved."));
		expect(said(page)).toBe("That was not saved. You have as many bookmarks as fit. Remove some first.");
		await page.waitFor(() => page.find("h1 [aria-pressed]").getAttribute("aria-pressed") === "false");
	}, bookmarksOf(someBookmarks.slice(0, 2), 2));
	// Busy is no answer yet.
	let refused = 0;
	const usual = bookmarksOf([]);
	await open("/system/7207301546731", async page => {
		await page.waitFor(() => page.all("h1 [aria-pressed]").length === 1);
		await page.click("h1 [aria-pressed]");
		await page.waitFor(() => changes(page.asked).length === 3);
		await page.waitFor(() => refused === 3);
		expect(page.find("h1 [aria-pressed]").getAttribute("aria-pressed")).toBe("true");
		// The answer has what changed, so the list needs no other read.
		expect(reads(page.asked)).toHaveLength(1);
	}, asked => asked.method === "POST" && asked.path.endsWith("/bookmarks") && refused++ < 2 ? { status: 429, body: {} } : usual(asked));
});

test("without accounts this browser keeps them and says so", async () => {
	const inBrowser = ({ path, method }: Asked): Answer => !path.startsWith("/v1/dashboard/bookmarks") ? undefined : method === "GET" ? { status: 200, body: { kept: "browser", most: 1000 } } : { status: 404, body: {} };
	await open("/system/7207301546731", async page => {
		await page.waitFor(() => page.all("h1 [aria-pressed]").length === 1);
		await page.click("h1 [aria-pressed]");
		await page.waitFor(() => page.storage.getItem(browserKey));
		expect(JSON.parse(page.storage.getItem(browserKey)!)).toMatchObject([{ place: "system-7207301546731", title: "Velloran Reach" }]);
		expect(changes(page.asked)).toEqual([]);
		await act(async () => { await page.router.navigate({ to: "/bookmarks" }); });
		await page.waitFor(() => titles(page).length === 1);
		expect(page.find("main header").textContent).toContain("kept in this browser only");
	}, inBrowser);
});

test("an older server shows no buttons, and an empty library shows how to fill it", async () => {
	await open("/system/7207301546731", async page => {
		await page.waitFor(() => page.asked.some(({ path }) => path === "/v1/dashboard/bookmarks") && page.all("h1 button").length > 0);
		expect(page.all("h1 [aria-pressed]")).toEqual([]);
	}, () => undefined);
	await open("/bookmarks", async page => {
		await page.waitFor(() => page.find("main").textContent!.includes("No bookmarks yet"));
		expect(page.find("main").textContent).toContain("beside the name of a system");
	}, bookmarksOf([]));
});

test("the search bar finds bookmarks by their title and tags", async () => {
	await open("/bookmarks", async page => {
		await page.waitFor(() => page.all(".find input").length === 1);
		await act(async () => page.find(".find input").focus());
		await page.type(".find input", "raw mat");
		await page.waitFor(() => page.all("[role=option]").some(({ textContent }) => textContent!.includes("Selenium field")));
		await page.click("[role=option]", "Selenium field");
		await page.waitFor(() => page.router.state.location.pathname === "/system/7207301546801");
		expect(page.router.state.location.search).toEqual({ tab: "bodies" } as never);
	});
});

test("the map has one mark for a system, only draws what is in view, and names what has room", () => {
	// The pictures of the ribbons need a page.
	const page = new Window(), before = Object.getOwnPropertyDescriptor(globalThis, "document");
	Object.defineProperty(globalThis, "document", { value: page.document, configurable: true });
	page.HTMLCanvasElement.prototype.getContext = () => null;
	const viewport = { width: 800, height: 600 };
	const system = { address: "5", name: "Two", position: [0, 0, 0] };
	const bookmark = (place: Bookmark | ReturnType<typeof systemPlace>, title: string): Bookmark => ({ ...place, title, note: "", color: "green", tags: [], added_at_unix: 1 });
	const marks = bookmarkMarks([
		bookmark(bodyPlace(system, 3), "Newest"), bookmark(systemPlace(system), "Older"), bookmark(systemPlace({ address: "6", position: [5, 0, 0] }), "Beside"),
		bookmark(systemPlace({ address: "7", position: [90_000, 0, 0] }), "Far away"), bookmark(stationPlace("8", "Nowhere"), "Nowhere"),
	]);
	expect(marks.map(({ address, label }) => [address, label])).toEqual([["5", "Newest +1"], ["6", "Beside"], ["7", "Far away"]]);
	const written: string[] = [];
	const ctx = new Proxy({} as Record<string, unknown>, { get: (kept, name: string) => name === "measureText" ? (text: string) => ({ width: 6 * text.length }) : name === "fillText" ? (text: string) => written.push(text) : kept[name] ?? (() => {}) }) as unknown as CanvasRenderingContext2D;
	const p = projection({ mode: "2d", target: { x: 0, y: 0, z: 0 }, distance: 600, yaw: 0, pitch: 60 } as never, viewport);
	const drawn = drawBookmarks(ctx, p, viewport, marks, "#000", 1);
	expect(drawn.map(({ address }) => address)).toEqual(["5", "6"]);
	// The title of the first would cover the mark beside it.
	const spots = nameBookmarks(ctx, viewport, drawn, [], { text: "#fff", halo: "#000" });
	expect(written).toEqual(["Beside"]);
	expect(spots.map(({ address, name }) => [address, !!name])).toEqual([["5", false], ["6", true]]);
	// One that is named already, such as the selection, is not named twice.
	written.length = 0;
	nameBookmarks(ctx, viewport, drawn, [{ ...spots[1]!, name: { left: 0, right: 1, baseline: 1 } }], { text: "#fff", halo: "#000" });
	expect(written).toEqual([]);
	written.length = 0;
	const many = drawBookmarks(ctx, p, viewport, bookmarkMarks(manyBookmarks(1000)).map((mark, index) => ({ ...mark, position: { x: index % 25 * 40 - 500, y: 0, z: Math.floor(index / 25) * 40 - 500 } })), "#000", 1);
	nameBookmarks(ctx, viewport, many, [], { text: "#fff", halo: "#000" });
	expect(written.length).toBeLessThanOrEqual(40);
	before ? Object.defineProperty(globalThis, "document", before) : Reflect.deleteProperty(globalThis, "document");
});
