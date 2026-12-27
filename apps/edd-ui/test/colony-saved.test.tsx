// Colony plans that an account or a browser keeps: what happens with two tabs, lost answers and somebody else.
import { afterEach, beforeEach, expect, test } from "bun:test";
import { QueryClient } from "@tanstack/react-query";
import { Window } from "happy-dom";
import { act } from "react";
import { colonyDepot, colonySite, planServer, savedPlan } from "../preview/colonies";
import { differences } from "../src/next/colony/compare";
import { limits, newStep, type Plan } from "../src/next/colony/plan";
import { browserKey, readShelf, type Kept } from "../src/next/commander/colonies/keep";
import { Book } from "../src/next/commander/colonies/store";
import { patience } from "../src/next/private-reads";
import { openCommander } from "./commander-page";

patience.wait = 1;
type Server = ReturnType<typeof planServer>;
type Answer = { status: number; body: unknown } | undefined;
const real = { fetch: globalThis.fetch, window: Object.getOwnPropertyDescriptor(globalThis, "window"), localStorage: Object.getOwnPropertyDescriptor(globalThis, "localStorage") };
let browser: Window;
beforeEach(() => {
	browser = new Window({ url: "http://fixture.test/" });
	for (const [name, value] of Object.entries({ window: browser, localStorage: browser.localStorage })) Object.defineProperty(globalThis, name, { value, writable: true, configurable: true });
});
afterEach(async () => {
	globalThis.fetch = real.fetch;
	for (const name of ["window", "localStorage"] as const) real[name] ? Object.defineProperty(globalThis, name, real[name]) : Reflect.deleteProperty(globalThis, name);
	await browser.close();
});

const one = savedPlan(), kept = (plan = one, revision = "first"): Kept => ({ revision, plan });
const noted = (notes: string) => (plan: Plan) => ({ ...plan, notes });
/** A tab with the plans of this server. `answer` can come between a request and the server. */
async function tab(server: Server, answer: (method: string, next: () => Answer) => Answer | Promise<Answer> = (_, next) => next(), account = "1") {
	const asked: { method: string; path: string; body: any; init: RequestInit }[] = [];
	const book = new Book(), client = new QueryClient(), key = ["plans", account], refused = { count: 0 };
	const fetchHere = (async (path: string, init: RequestInit = {}) => {
		const method = init.method ?? "GET", body = init.body ? JSON.parse(String(init.body)) : {};
		asked.push({ method, path, body, init });
		const found = await answer(method, () => server.answer(path, method, body));
		if (!found) throw new TypeError("offline");
		return Response.json(structuredClone(found.body), { status: found.status });
	}) as unknown as typeof fetch;
	const use = () => { globalThis.fetch = fetchHere; };
	use();
	book.page = { client, key, onRefused: () => { refused.count++; } };
	client.setQueryData(key, await readShelf(new AbortController().signal));
	const shelf = () => client.getQueryData<{ plans: Kept[] }>(key)!;
	return { book, asked, shelf, use, client, key, refused, draft: (id = "one") => book.drafts().get(id), changes: () => asked.filter(({ method }) => method !== "GET") };
}
async function until(condition: () => unknown) {
	for (let attempt = 0; attempt < 200 && !condition(); attempt++) await Bun.sleep(1);
	expect(Boolean(condition())).toBeTrue();
}
const done = (book: Book) => until(() => book.drafts().size === 0);

test("quick changes are sent one after the other, each over the one before, and nothing is read again", async () => {
	const server = planServer([kept()]), { book, changes, asked, shelf, draft } = await tab(server, async (_, next) => { await Bun.sleep(3); return next(); });
	book.change("one", noted("a"));
	book.change("one", plan => ({ ...plan, goal: "farm" }));
	book.change("one", noted("ab"));
	expect(draft()!.plan).toMatchObject({ notes: "ab", goal: "farm" });
	await done(book);
	// The second one waited for the answer to the first, and has everything since then.
	expect(changes().map(({ body }) => [body.was, body.plan.notes, body.plan.goal])).toEqual([["first", "a", "steel"], [changes()[0]!.body.revision, "ab", "farm"]]);
	expect(asked.filter(({ method }) => method === "GET")).toHaveLength(1);
	expect(server.plans).toMatchObject([{ plan: { notes: "ab", goal: "farm" } }]);
	expect(shelf().plans[0]!.revision).toBe(server.plans[0]!.revision);
});

test("typing is saved after the last key, when the field is left, and when the page is hidden", async () => {
	const server = planServer([kept()]), { book, changes } = await tab(server);
	book.change("one", noted("B"), true);
	book.change("one", noted("Br"), true);
	await Bun.sleep(5);
	expect(changes()).toHaveLength(0);
	book.settle("one");
	await done(book);
	expect(changes().map(({ body }) => body.plan.notes)).toEqual(["Br"]);
	book.change("one", noted("Bring"), true);
	browser.document.dispatchEvent(new browser.Event("visibilitychange"));
	await done(book);
	expect(changes().at(-1)).toMatchObject({ body: { plan: { notes: "Bring" } }, init: { keepalive: true, credentials: "same-origin", referrerPolicy: "same-origin" } });
});

test("two tabs never overwrite each other, and the player has three choices", async () => {
	for (const choice of ["mine", "other", "both"] as const) {
		const server = planServer([kept()]), here = await tab(server), there = await tab(server);
		there.book.change("one", noted("There"));
		await done(there.book);
		here.use();
		here.book.change("one", noted("Here"));
		await until(() => here.draft()?.problem);
		expect(here.draft()).toMatchObject({ plan: { notes: "Here" }, problem: { other: { plan: { notes: "There" } } } });
		expect(server.plans).toMatchObject([{ plan: { notes: "There" } }]);
		// More changes wait for the decision, too.
		here.book.change("one", plan => ({ ...plan, goal: "farm" }));
		await Bun.sleep(3);
		expect(here.changes()).toHaveLength(1);
		const copy = here.book.choose("one", choice);
		await done(here.book);
		const notes = server.plans.map(({ plan }) => [plan.id, plan.notes, plan.goal]);
		expect(notes).toEqual({ mine: [["one", "Here", "farm"]], other: [["one", "There", "steel"]], both: [[copy, "Here", "farm"], ["one", "There", "steel"]] }[choice] as never);
		expect(here.shelf().plans.map(({ plan }) => plan.notes).toSorted()).toEqual(notes.map(([, text]) => text as string).toSorted());
	}
});

test("the same change in two tabs is no conflict", async () => {
	const server = planServer([kept()]), here = await tab(server), there = await tab(server);
	there.book.change("one", noted("Same"));
	await done(there.book);
	here.use();
	here.book.change("one", noted("Same"));
	await done(here.book);
	expect(here.shelf().plans[0]!.revision).toBe(server.plans[0]!.revision);
});

test("a change whose answer was lost is not taken for somebody else's", async () => {
	const server = planServer([kept()]);
	let lose = true;
	const { book, draft } = await tab(server, (method, next) => {
		const answer = next();
		if (method === "GET" || !lose) return answer;
		lose = false;
		return undefined;
	});
	book.change("one", noted("First"));
	await until(() => draft()?.problem);
	expect(draft()!.problem).toEqual({ why: "The server did not answer." });
	expect(server.plans[0]!.plan.notes).toBe("First");
	// The player goes on, and that is sent with the next change.
	book.change("one", noted("Second"));
	await done(book);
	expect(server.plans[0]!.plan.notes).toBe("Second");
});

test("a failed change stays until it is saved or given up", async () => {
	const server = planServer([kept()]);
	let status = 503;
	const { book, draft, changes, shelf } = await tab(server, (method, next) => method === "GET" || status === 200 ? next() : { status, body: { error: "accounts_unavailable" } });
	book.change("one", noted("Mine"));
	await until(() => draft()?.problem);
	// It asked again by itself first.
	expect(changes().length).toBeGreaterThan(1);
	expect(draft()).toMatchObject({ plan: { notes: "Mine" }, problem: { why: "The server is busy." } });
	const leaving = new browser.Event("beforeunload", { cancelable: true });
	browser.dispatchEvent(leaving);
	expect(leaving.defaultPrevented).toBeTrue();
	status = 200;
	book.again("one");
	await done(book);
	expect(server.plans[0]!.plan.notes).toBe("Mine");
	const free = new browser.Event("beforeunload", { cancelable: true });
	browser.dispatchEvent(free);
	expect(free.defaultPrevented).toBeFalse();
	status = 400;
	book.change("one", noted("Refused"));
	await until(() => draft()?.problem);
	book.giveUp("one");
	expect([draft(), shelf().plans[0]!.plan.notes]).toEqual([undefined, "Mine"]);
});

test("a new plan whose answer was lost can still be deleted", async () => {
	const server = planServer([]);
	let lose = true;
	const { book, draft } = await tab(server, (method, next) => { const answer = next(); return lose && method !== "GET" ? undefined : answer; });
	book.add(one);
	await until(() => draft()?.problem);
	expect(server.plans).toHaveLength(1);
	lose = false;
	book.remove("one");
	await done(book);
	expect(server.plans).toHaveLength(0);
});

test("a change can be given up while it is being tried again", async () => {
	for (const status of [200, 400]) {
		const server = planServer([kept()]);
		let isBroken = true, asked = 0;
		const { book, draft, shelf } = await tab(server, async (method, next) => {
			if (method === "GET") return next();
			if (isBroken) return { status: 400, body: {} };
			asked++;
			await Bun.sleep(5);
			return status === 200 ? next() : { status, body: {} };
		});
		book.change("one", noted("Mine"));
		await until(() => draft()?.problem);
		isBroken = false;
		book.change("one", noted("More"));
		await until(() => asked === 1);
		book.giveUp("one");
		await Bun.sleep(10);
		expect([draft(), asked]).toEqual([undefined, 1]);
		// What the page shows is what is there.
		expect(shelf().plans[0]!.plan.notes).toBe(server.plans[0]!.plan.notes);
	}
});

test("a deleted plan can come back, and one that changed elsewhere is not deleted silently", async () => {
	const server = planServer([kept()]), here = await tab(server), there = await tab(server);
	there.book.change("one", noted("There"));
	await done(there.book);
	here.use();
	here.book.remove("one");
	await until(() => here.draft()?.problem);
	expect(here.draft()).toMatchObject({ plan: null, problem: { other: { plan: { notes: "There" } } } });
	expect(server.plans).toHaveLength(1);
	here.book.choose("one", "mine");
	await done(here.book);
	expect(server.plans).toHaveLength(0);
	// Undo, even before the deletion was answered.
	here.book.add(one);
	here.book.remove("one");
	here.book.add(one);
	await done(here.book);
	expect(server.plans.map(({ plan }) => plan.notes)).toEqual([one.notes]);
	// The other tab still shows it as it was before all of that.
	there.use();
	server.plans = [];
	there.book.change("one", noted("Late"));
	await until(() => there.draft()?.problem);
	expect(there.draft()!.problem).toEqual({ other: null });
	there.book.choose("one", "mine");
	await done(there.book);
	expect(server.plans.map(({ plan }) => plan.notes)).toEqual(["Late"]);
});

test("another account in the same browser gets nothing, and nothing of it is lost", async () => {
	const server = planServer([kept()], "1"), { book, draft, client, key, refused } = await tab(server, (method, next) => method === "GET" ? next() : { status: 409, body: { error: "other_account" } });
	client.setQueryData(["account"], {});
	book.change("one", noted("Mine"));
	await until(() => draft()?.problem);
	expect(draft()!.problem).toEqual({ why: "Somebody else has signed in with this browser." });
	// The page asks who that is.
	expect(client.getQueryState(["account"])!.isInvalidated).toBeTrue();
	expect(refused.count).toBe(0);
	expect(client.getQueryData<{ account: string }>(key)!.account).toBe("1");
});

test("the browser keeps plans on a server without accounts, with the same rules", async () => {
	globalThis.fetch = (async () => Response.json({ kept: "browser", most: 2 })) as unknown as typeof fetch;
	const server = { plans: [], answer: () => ({ status: 200, body: { kept: "browser", most: 2 } }) } as unknown as Server;
	const here = await tab(server), there = await tab(server), stored = () => JSON.parse(browser.localStorage.getItem(browserKey)!) as Kept[];
	here.book.add(one);
	// The browser keeps it at once, so that closing the page loses nothing.
	expect(stored().map(({ plan }) => plan.id)).toEqual(["one"]);
	await done(here.book);
	there.book.add(savedPlan({ notes: "There" }));
	await until(() => there.draft()?.problem);
	expect(there.draft()!.problem).toMatchObject({ other: { plan: { notes: one.notes } } });
	there.book.choose("one", "other");
	here.book.add(savedPlan({ id: "two" }));
	here.book.add(savedPlan({ id: "three" }));
	await until(() => here.draft("three")?.problem);
	expect(here.draft("three")!.problem).toEqual({ why: "You have as many plans as fit. Delete one first." });
	here.book.giveUp("three");
	here.book.remove("one");
	await done(here.book);
	expect(stored().map(({ plan }) => plan.id)).toEqual(["two"]);
	// One of a newer version is named, and stays when others change.
	browser.localStorage.setItem(browserKey, JSON.stringify([...stored(), { revision: "new", plan: { version: 2, id: "next", system: { name: "Later" } } }]));
	expect((await tab(server)).client.getQueryData(["plans", "1"])).toMatchObject({ plans: [{ plan: { id: "two" } }], unreadable: ["Later"] });
	here.book.change("two", noted("More"));
	await done(here.book);
	expect(stored().map(({ plan }) => plan.id)).toEqual(["two", "next"] as never);
});

test("what a browser kept without an account moves over once, and stays until it did", async () => {
	const left = [kept(one, "a"), kept(savedPlan({ id: "two" }), "b")];
	browser.localStorage.setItem(browserKey, JSON.stringify(left));
	const server = planServer([kept(savedPlan({ notes: "Changed since" }), "c")]);
	let offline = true;
	const { book } = await tab(server, (method, next) => method !== "GET" && offline && server.plans.length > 1 ? undefined : next());
	expect(await book.takeFromBrowser()).toBe("The server did not answer.");
	// The first had the ID of a plan that is there, so it is another one now.
	expect(server.plans.map(({ plan }) => plan.notes)).toEqual([one.notes, "Changed since"]);
	expect(JSON.parse(browser.localStorage.getItem(browserKey)!)).toEqual([left[1]]);
	offline = false;
	expect(await book.takeFromBrowser()).toBeUndefined();
	expect(server.plans.map(({ plan }) => plan.id).toSorted()).toEqual([expect.any(String), "one", "two"].toSorted((a, b) => String(a) < String(b) ? -1 : 1));
	expect(JSON.parse(browser.localStorage.getItem(browserKey)!)).toEqual([]);
});

test("the page falls back to the browser on a server that knows no plans yet", async () => {
	const { client, key } = await tab({ plans: [], answer: () => ({ status: 404, body: {} }) } as unknown as Server);
	expect(client.getQueryData(key)).toEqual({ kept: "browser", most: 100, plans: [], unreadable: [] });
});

test("the differences of two versions are in words, whatever order the fields have", () => {
	const [a, b, c] = one.steps as [Plan["steps"][0], Plan["steps"][0], Plan["steps"][0]];
	expect(differences(one, { ...JSON.parse(JSON.stringify(one, Object.keys({ ...one, ...a, address: 0, two: 0, three: 0 }).toSorted())), updated_at: "2026-01-01T00:00:00.000Z" })).toEqual([]);
	expect(differences({ ...one, notes: "Mine", bodies: [{ id: 5, orbit: 1 }] }, { ...one, goal: "farm", points: { two: 1, three: 0 }, bodies: [{ id: 5, orbit: 2 }], steps: [b, { ...a, name: "Port", state: "built", body: null }, newStep("satellite", 5)] })).toEqual([
		{ what: "Only here", mine: "Refinery Hub", other: "Satellite" },
		{ what: "Civilian Outpost", mine: "without a name, at body number 5, planned", other: "named Port, no body yet, built" },
		{ what: "Order", mine: "Civilian Outpost, Civilian Planetary Outpost", other: "Civilian Planetary Outpost, Port" },
		{ what: "Goal", mine: "Steel and CMM composites", other: "Farm world" },
		{ what: "Points you already have", mine: "0 T2, 0 T3", other: "1 T2, 0 T3" },
		{ what: "Your entries about bodies", mine: "For 1", other: "For 1, not the same" },
		{ what: "Notes", mine: "Mine", other: "None" },
	]);
	expect(c.building).toBe("refinery_hub");
});

const answers = (path: string) => path.endsWith("/commander/construction") ? { ...colonyDepot, sites: [colonySite] } : undefined;
const main = () => document.querySelector("main")!, words = () => main().textContent!.replace(/\s+/g, " ");
async function shows(text: string) {
	for (let attempt = 0; attempt < 200 && !words().includes(text); attempt++) await act(async () => { await Bun.sleep(5); });
	expect(words()).toContain(text);
}
const press = (label: string) => act(async () => { [...main().querySelectorAll<HTMLElement>("button, a, summary")].find(one => one.textContent!.trim().startsWith(label))!.click(); });

test("the page compares two versions, and shows what was typed in the field", async () => {
	const server = planServer([kept()]);
	const page = await openCommander("/commander?tab=colonies&plan=one", undefined, undefined, answers, { account: () => "1", server: server.answer.bind(server) });
	try {
		await shows("Build order");
		expect(words()).not.toContain("aren't saved");
		server.plans = [kept(savedPlan({ notes: "There" }), "second")];
		const notes = document.querySelector<HTMLTextAreaElement>("textarea")!;
		await act(async () => {
			Object.getOwnPropertyDescriptor(Object.getPrototypeOf(notes), "value")!.set!.call(notes, " Here ");
			notes.dispatchEvent(new page.window.Event("input", { bubbles: true }) as unknown as Event);
		});
		await shows("was also changed in another tab or on another device, so yours isn't saved.");
		expect(notes.value).toBe(" Here ");
		await press("Compare and choose");
		expect([...main().querySelectorAll("[tabindex='-1'] li p")].map(({ textContent }) => textContent)).toEqual(["Yours:  Here ", "The other one: There"]);
		await press("Keep only the other one");
		expect(document.querySelector<HTMLTextAreaElement>("textarea")!.value).toBe("There");
		expect(words()).not.toContain("Two versions");
	} finally { await page.close(); }
});

test("somebody else who signs in never sees what the first one left", async () => {
	let who = "1";
	const [first, second] = [planServer([kept()], "1"), planServer([], "2")];
	const page = await openCommander("/commander?tab=colonies&plan=one", undefined, undefined, answers, { account: () => who, server: (path, method, body) => (who === "1" ? first : second).answer(path, method, body) });
	try {
		await shows("Build order");
		who = "2";
		await press("Civilian Outpost");
		await press("Later");
		await shows("That plan is not here any more.");
		expect(words()).toContain("No plans yet");
		expect(words()).not.toContain(one.system.name);
		expect([first.plans, second.plans]).toEqual([[kept()], []]);
		// Their own plans, and the change that was not saved, are there once they come back.
		who = "1";
		await act(async () => { await page.client.invalidateQueries({ queryKey: ["account"] }); });
		await shows("The plan for Ossa Hollow isn't saved. Somebody else has signed in with this browser.");
		await press("Try again");
		for (let attempt = 0; attempt < 100 && first.plans[0]!.revision === "first"; attempt++) await act(async () => { await Bun.sleep(5); });
		expect(first.plans[0]!.plan.steps[0]!.building).toBe("civilian_surface_outpost");
	} finally { await page.close(); }
});

test("the limits of the page are those of the server", async () => {
	const rust = await Bun.file(new URL("../../../edd-accounts/src/colony_plans.rs", import.meta.url)).text();
	const read = (name: string) => rust.match(new RegExp(`const ${name}: \\w+ = ([\\d_ <]+);`))![1]!.replaceAll("_", "").split("<<").map(Number).reduce((value, shift) => value << shift);
	expect({ steps: read("MOST_STEPS"), bodies: read("MOST_BODIES"), sites: read("MOST_SITES"), points: read("MOST_POINTS"), name: read("MAX_NAME"), notes: read("MAX_NOTES"), bytes: read("MOST_PLAN_BYTES") }).toEqual(limits);
	expect(read("MOST_COLONY_PLANS")).toBe(100);
});
