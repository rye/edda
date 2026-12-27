// Whom a commander supports and opposes: the list and its changes, the buttons beside a name, and what the searches take from it.
import { afterEach, expect, test } from "bun:test";
import type { Window } from "happy-dom";
import type { CommanderReads } from "../src/next/commander-api";
import { answerPlace } from "../preview/places";
import { answerSearch } from "../preview/search";
import { someStances, stanceServer } from "../preview/stances";
import { act } from "react";
import { modes } from "../src/next/search-modes";
import { emptyDraft, joinNames, namesOf, readDraft } from "../src/next/search-fields";
import { formerPowers, powers } from "../src/next/powers";
import { browserKey, changed, named, nameOf, powerOf, type Stance } from "../src/next/stances/api";
import { choicesOf, presetsFor, started } from "../src/next/stances/fill";
import { typed } from "../src/next/stances/panel";
import type { Stances } from "../src/next/stances/state";
import { openCommander, type CommanderPage } from "./commander-page";

type Answer = { status: number; body: unknown } | undefined;
type Server = (path: string, method: string, body: Record<string, unknown>) => Answer | Promise<Answer>;
let page: CommanderPage | undefined;
afterEach(async () => { await page?.close(); page = undefined; });

const path = "/v1/dashboard/stances", reputation = "/commander?tab=ranks&view=reputation";
interface Asked { path: string; method: string; body: Record<string, any> }
async function open(address: string, first: readonly Stance[] | Server = someStances, change?: (reads: CommanderReads) => void, account: (() => string) | null = () => "1", before?: (window: Window) => void) {
	const asked: Asked[] = [], own = typeof first === "function" ? first : stanceServer(first);
	const opened = page = await openCommander(address, change, undefined, undefined, { account: account ?? undefined, before, server: async (target, method, body) => {
		const url = new URL(target, "http://fixture.test");
		asked.push({ path: url.pathname, method, body });
		if (url.pathname === "/v1/dashboard/commanders") return { status: 200, body: { commanders: [{ id: "synthetic", name: "Example Pilot", is_available: true }] } };
		if (url.pathname === path) return own(url.pathname, method, body);
		return url.pathname.includes("/galaxy/") ? answerPlace(url.pathname, url.searchParams, body) ?? answerSearch(url.pathname, body) : undefined;
	} });
	const button = (label: string, index = 0) => {
		const found = [...document.querySelectorAll<HTMLElement>("button")].filter(element => (element.getAttribute("aria-label") ?? element.textContent) === label)[index];
		if (!found) throw new Error(`No button “${label}”`);
		return found;
	};
	return Object.assign(opened, {
		sentTo: (end: string) => asked.filter(one => one.path.endsWith(end) && one.method !== "GET").map(({ body }) => body), button,
		has: (label: string) => [...document.querySelectorAll("button")].some(element => (element.getAttribute("aria-label") ?? element.textContent) === label),
		pressed: (label: string) => button(label).getAttribute("aria-pressed") === "true",
		said: () => [...document.querySelectorAll("body > [role=status] > span")].map(({ textContent }) => textContent).join(),
		value: (name: string) => document.querySelector<HTMLInputElement>(`.search-form [name="${name}"]`)!.value,
		names: (label: string) => opened.all(`.search-names ul[aria-label="${label}"] li button`).map(({ firstChild, childNodes }) => (childNodes[1] ?? firstChild)!.textContent),
	});
}
const listOf = (stances: readonly Stance[]): Stances => ({
	list: stances.filter(({ side }) => side !== "neither"), of: () => undefined, set: () => {}, remove: () => {},
	names: (side, kind) => stances.filter(one => one.side === side && (!kind || one.kind === kind)).map(({ name }) => name),
});
const pledged = (power: string) => (reads: CommanderReads) => { reads.powerplay.pledge!.power = power; };
const mode = (id: string) => modes.find(one => one.id === id)!;

test("a name means the same however it is written", () => {
	expect([powerOf("Edmund Mahon"), powerOf("edmund_mahon"), powerOf("Li Yong-Rui"), powerOf("Nobody")]).toEqual(["edmund_mahon", "edmund_mahon", "li_yong_rui", undefined]);
	expect([typed("ALLIANCE"), typed(" Example Guild "), typed("aisling duval"), typed("  ")]).toEqual([
		{ kind: "superpower", name: "alliance" }, { kind: "faction", name: "Example Guild" }, { kind: "power", name: "aisling_duval" }, undefined]);
	// Nobody can take a side on those.
	expect([named("superpower", "independent"), named("power", null)]).toEqual([undefined, undefined]);
	for (const power of powers) expect(powerOf(nameOf({ kind: "power", name: power }))).toBe(power);
});

test("a change has the same result on the page and on the server", () => {
	const guild = { kind: "faction", name: "Example Guild" } as const;
	const list = changed(changed([], { ...guild, side: "support" }), { kind: "power", name: "edmund_mahon", side: "oppose" });
	expect(list.map(({ name }) => name)).toEqual(["edmund_mahon", "Example Guild"]);
	expect(changed(list, { ...guild, name: "EXAMPLE GUILD", side: "oppose" })[1]).toEqual({ ...guild, side: "oppose" });
	expect(changed(list, guild)).toEqual([list[0]]);
});

test("one press takes a side, another changes it, and the third takes it back with an Undo", async () => {
	const page = await open("/system/7207301546731");
	await page.until(() => page.has("Support Praxis Logistics"));
	expect([page.pressed("Support Velloran Cooperative"), page.pressed("Oppose Free Haulers of Osk"), page.pressed("Support Praxis Logistics")]).toEqual([true, true, false]);
	await page.click(page.button("Support Praxis Logistics"));
	// Beside each of its names.
	expect(page.all('[aria-label="Support Praxis Logistics"]').map(element => element.getAttribute("aria-pressed"))).toEqual(["true", "true"]);
	await page.click(page.button("Oppose Praxis Logistics"));
	expect([page.pressed("Support Praxis Logistics"), page.pressed("Oppose Praxis Logistics")]).toEqual([false, true]);
	await page.click(page.button("Oppose Praxis Logistics"));
	expect(page.pressed("Oppose Praxis Logistics")).toBe(false);
	expect(page.said()).toBe("Praxis Logistics is off your list.");
	await page.click(page.button("Undo"));
	expect([page.pressed("Oppose Praxis Logistics"), page.said()]).toEqual([true, "Praxis Logistics is back on your list."]);
	const one = { kind: "faction", name: "Praxis Logistics" };
	expect(page.sentTo("/stances")).toEqual([{ ...one, side: "support" }, { ...one, was: "support", side: "oppose" }, { ...one, was: "oppose" }, { ...one, side: "oppose" }]
		.map(change => ({ account: "1", commander: "synthetic", changes: [change] })));
	// The words are there for eyes that don't know the icons, and the state for everybody.
	expect(page.button("Support Praxis Logistics").textContent).toBe("Support");
	expect(page.button("Oppose Praxis Logistics").textContent).toBe("OpposedStop opposing");
});

test("a change that fails is taken back, and the page says why", async () => {
	const server = stanceServer();
	let answer: Answer = { status: 503, body: { error: "unavailable" } };
	const page = await open("/system/7207301546731", (path, method, body) => method === "GET" ? server(path) : answer ?? server(path, method, body));
	await page.until(() => page.has("Support Praxis Logistics"));
	for (const [status, error, why] of [[503, "commander_reader_busy", "The server is busy."], [500, "unavailable", "The server did not answer."], [409, "changed_elsewhere", "It was changed elsewhere meanwhile"], [409, "too_many_stances", "Your list is full."]] as const) {
		answer = { status, body: { error } };
		await page.click(page.button("Support Praxis Logistics"));
		await page.until(() => page.said().includes(why));
		expect(page.said()).toStartWith(`Your choice about Praxis Logistics was not saved. ${why}`);
		expect(page.pressed("Support Praxis Logistics")).toBe(false);
	}
});

test("nobody sees or changes the list of somebody who signed in with another tab", async () => {
	const first = stanceServer(), second = stanceServer([], 200, "2");
	let who = "1";
	const page = await open(reputation, (path, method, body) => (who === "1" ? first : second)(path, method, body), undefined, () => who);
	await page.until(() => page.has("Remove Alliance from your list"));
	who = "2";
	await page.click(page.button("Remove Alliance from your list"));
	await page.until(() => page.text().includes("Nobody yet"));
	expect(page.has("Remove Aisling Duval from your list")).toBe(false);
	expect((first(path)!.body as { stances: Stance[] }).stances).toHaveLength(5);
	expect((second(path)!.body as { stances: Stance[] }).stances).toEqual([]);
});

test("the list is kept on the page of the commander", async () => {
	const page = await open(reputation);
	const names = (title: string) => page.all(`section[aria-label="${title}"] li strong`).map(({ textContent }) => textContent);
	await page.until(() => names("You support").length === 3);
	expect([names("You support"), names("You oppose")]).toEqual([["Aisling Duval", "Alliance", "Velloran Cooperative"], ["Archon Delaine", "Free Haulers of Osk"]]);
	await page.click(page.button("Remove Alliance from your list"));
	expect([names("You support"), page.said()]).toEqual([["Aisling Duval", "Velloran Cooperative"], "Alliance is off your list."]);
	// The button that had the focus is gone.
	expect(document.activeElement?.getAttribute("aria-label")).toBe("Your list");
	await page.click(page.button("Undo"));
	expect(names("You support")).toEqual(["Aisling Duval", "Alliance", "Velloran Cooperative"]);
	const input = page.all("form input").find(element => element.closest("form")!.textContent!.includes("Add somebody"))!;
	await page.type(input, "jerome archer");
	expect(page.text()).toContain("Power.");
	await page.click(page.button("Oppose"));
	expect(names("You oppose")).toEqual(["Archon Delaine", "Jerome Archer", "Free Haulers of Osk"]);
	expect((input as HTMLInputElement).value).toBe("");
});

test("the pledge in the journal is only suggested, and a no is remembered", async () => {
	const server = stanceServer([]);
	const page = await open(reputation, server, pledged("Nakato Kaine"));
	await page.until(() => page.has("No, thanks"));
	expect(page.text()).toContain("Your journal says that you are pledged to Nakato Kaine.");
	expect(page.sentTo("/stances")).toEqual([]);
	await page.click(page.button("No, thanks"));
	expect(page.has("No, thanks")).toBe(false);
	expect(page.text()).toContain("Nobody yet");
	expect((server(path)!.body as { stances: Stance[] }).stances).toEqual([{ kind: "power", name: "nakato_kaine", side: "neither" }]);
	await page.close();
	const again = await open(reputation, server, pledged("Nakato Kaine"));
	await again.until(() => again.text().includes("Nobody yet"));
	expect(again.has("No, thanks")).toBe(false);
	await again.close();
	// Somebody who takes the pledged power off the list has answered too.
	const third = await open(reputation, stanceServer([{ kind: "power", name: "nakato_kaine", side: "support" }]), pledged("Nakato Kaine"));
	await third.until(() => third.has("Remove Nakato Kaine from your list"));
	await third.click(third.button("Remove Nakato Kaine from your list"));
	expect(third.has("No, thanks")).toBe(false);
});

test("without accounts the browser keeps the list of each commander", async () => {
	const kept = () => ({ status: 200, body: { kept: "browser", commander: "synthetic", most: 2 } });
	const page = await open(reputation, kept, undefined, null, window => window.localStorage.setItem(browserKey("synthetic"), JSON.stringify([{ kind: "superpower", name: "empire", side: "oppose" }])));
	await page.until(() => page.has("Remove Empire from your list"));
	await page.click(page.button("Support Federation"));
	const stored = () => JSON.parse(localStorage.getItem(browserKey("synthetic"))!) as Stance[];
	expect(stored().map(({ name, side }) => [name, side])).toEqual([["empire", "oppose"], ["federation", "support"]]);
	expect(page.sentTo("/stances")).toEqual([]);
	await page.click(page.button("Support Alliance"));
	await page.until(() => page.said() !== "");
	expect([page.said(), stored().length]).toEqual(["Your choice about Alliance was not saved. Your list is full. Take somebody off it first.", 2]);
});

test("a server that is older than the page has no buttons, and everything else stays", async () => {
	const page = await open("/system/7207301546731", () => ({ status: 404, body: { error: "missing" } }));
	await page.until(() => page.text().includes("Praxis Logistics"));
	expect(page.has("Support Praxis Logistics")).toBe(false);
});

test("Politics starts with the list, and a change there stays there", async () => {
	const page = await open("/search?mode=politics");
	await page.until(() => page.names("I support").length === 3);
	expect([page.names("I support"), page.names("I oppose")]).toEqual([["Aisling Duval", "Alliance", "Velloran Cooperative"], ["Archon Delaine", "Free Haulers of Osk"]]);
	expect(page.text()).toContain("Aisling Duval, Alliance, Velloran Cooperative, Archon Delaine, and Free Haulers of Osk are on your list. What you change here only counts for this search.");
	// Nothing is searched for by itself.
	expect(page.sentTo("/opportunities")).toEqual([]);
	await page.click(page.find(".search-names li button", "Alliance"));
	expect(page.names("I support")).toEqual(["Aisling Duval", "Velloran Cooperative"]);
	await page.click(page.button("The ones I oppose"));
	expect(page.names("I oppose")).toEqual([]);
	await page.click(page.button("The ones I oppose"));
	await page.click(page.button("Search", 0));
	await page.until(() => page.sentTo("/opportunities").length === 1);
	// The API gets names, and knows nothing of a list.
	expect(page.sentTo("/opportunities")[0].filter).toMatchObject({ support: { powers: ["aisling_duval"], factions: ["Velloran Cooperative"] }, oppose: { powers: ["archon_delaine"], factions: ["Free Haulers of Osk"] } });
	expect(page.sentTo("/stances")).toEqual([]);
	// So has the address, for somebody with another list.
	expect(page.router.state.location.href).toContain("Aisling");
});

test("a link with names is not filled in with others", () => {
	const { fields } = mode("politics"), stances = listOf(someStances), empty = emptyDraft(mode("politics"));
	const link = { ...empty, support: joinNames(["Edmund Mahon"]) };
	expect(started(fields, link, stances)).toBe(link);
	expect(started(fields, empty, undefined)).toBe(empty);
	expect(namesOf(started(fields, empty, stances).support)).toEqual(["Aisling Duval", "Alliance", "Velloran Cooperative"]);
	expect(started(mode("systems").fields, emptyDraft(mode("systems")), stances)).toEqual(emptyDraft(mode("systems")));
});

test("each field offers those that it can take", () => {
	const stances = listOf([...someStances, { kind: "power", name: "zachary_hudson", side: "support" }]);
	const offered = (id: string, key: string, side: "support" | "oppose" = "support") => choicesOf(mode(id).fields.find(field => field.key === key)!, stances, side).map(({ value }) => value);
	expect(offered("colonies", "claim_faction")).toEqual(["Velloran Cooperative"]);
	// A former power controls nothing, so nobody offers it. Links with it still work.
	expect(Object.keys(formerPowers)).toContain("zachary_hudson");
	expect(offered("colonies", "departure_power")).toEqual(["aisling_duval"]);
	expect(readDraft(mode("colonies"), { ...emptyDraft(mode("colonies")), departure_power: "zachary_hudson" }).problems).toEqual({});
	expect(choicesOf(mode("politics").fields[0], stances, "support").map(({ label }) => label)).not.toContain("Zachary Hudson");
	expect(offered("colonies", "claim_allegiance")).toEqual(["alliance"]);
	expect(offered("systems", "faction", "oppose")).toEqual(["Free Haulers of Osk"]);
	expect(offered("systems", "allegiances").map(name => name.toLowerCase())).toEqual(["alliance"]);
});

test("an Undo never reaches the list of another commander", async () => {
	const lists = { ines: stanceServer([], 200, "1", "ines"), vesper: stanceServer(someStances, 200, "1", "vesper") };
	const opened = page = await openCommander(reputation, undefined, undefined, undefined, { account: () => "1", server: async (target, method, body) => {
		const url = new URL(target, "http://fixture.test");
		if (url.pathname === "/v1/dashboard/commanders") return { status: 200, body: { commanders: ["vesper", "ines"].map(id => ({ id, name: id, is_available: true })) } };
		return url.pathname === path ? lists[(url.searchParams.get("commander") ?? body.commander) as "ines"](path, method, body) : undefined;
	} });
	const button = (label: string) => [...document.querySelectorAll<HTMLElement>("button")].find(element => (element.getAttribute("aria-label") ?? element.textContent) === label);
	const kept = (id: "ines" | "vesper") => (lists[id](path)!.body as { stances: Stance[] }).stances.length;
	await opened.until(() => button("Remove Alliance from your list") !== undefined);
	await opened.click(button("Remove Alliance from your list")!);
	const choice = document.querySelector<HTMLSelectElement>(".commander-select select")!;
	await act(async () => { choice.value = "ines"; choice.dispatchEvent(new (window as unknown as { Event: typeof Event }).Event("change", { bubbles: true })); });
	await opened.until(() => opened.text().includes("Nobody yet"));
	await opened.click(button("Undo")!);
	expect([kept("vesper"), kept("ines")]).toEqual([4, 0]);
	expect(document.body.textContent).toContain("Another list is open now, so nothing was put back.");
});

test("presets are for whomever the commander supports", () => {
	const systems = mode("systems").presets!.items, colonies = mode("colonies").presets!.items;
	const labels = (items: typeof systems, stances?: Stances) => presetsFor(items, stances).map(({ label }) => label).filter(label => / my | of | Aisling| Edmund/.test(label));
	// Nobody on the list: the presets ask, and those that need two names stay away.
	expect(labels(systems)).toEqual(["Influence of my faction", "Systems my power can acquire"]);
	expect(presetsFor(systems)[1]).toMatchObject({ ask: { key: "acquisition_power" }, fields: { acquisition_power: "" } });
	expect(labels(colonies)).toEqual(["Colonies from my faction", "Colonies in my power’s reach"]);
	const one = listOf(someStances);
	expect(presetsFor(systems, one)[1]).toMatchObject({ label: "Systems my power can acquire", fields: { acquisition_power: "Aisling Duval" } });
	expect(presetsFor(colonies, one).at(-1)!.fields).toMatchObject({ claim_faction: "Velloran Cooperative", departure_power: "aisling_duval" });
	// Several: one each, and not too many.
	const several = listOf([...someStances, ...["edmund_mahon", "jerome_archer", "li_yong_rui"].map(name => ({ kind: "power", name, side: "support" }) as const)]);
	expect(presetsFor(systems, several).map(({ label }) => label)).toEqual(["Influence of my faction", "Systems Aisling Duval can acquire", "Systems Edmund Mahon can acquire", "Systems Jerome Archer can acquire"]);
	// None of them knows a side by itself.
	for (const { presets } of modes) for (const preset of presetsFor(presets?.items ?? [])) for (const [key, value] of Object.entries(preset.fields)) if (/faction|power$|allegiance/.test(key)) expect(value).toBe("");
});

test("the Overview has the three most urgent things nearby, and leads to all", async () => {
	const page = await open("/commander");
	const panel = () => page.all("section").find(({ textContent }) => textContent!.startsWith("Where you can help"));
	await page.until(() => (panel()?.querySelectorAll("li").length ?? 0) > 0);
	expect([...panel()!.querySelectorAll("li strong")].map(({ textContent }) => textContent)).toEqual([
		"Fight for Velloran Cooperative against Free Haulers of Osk in Velloran Reach.", "Reinforce Osk Tarrin for Aisling Duval.", "Undermine Archon Delaine in Hiluwa."]);
	expect(page.sentTo("/opportunities")).toEqual([expect.objectContaining({ limit: 3, filter: expect.objectContaining({ include_outdated: false }) })]);
	expect(new URL([...panel()!.querySelectorAll("a")].find(({ textContent }) => textContent === "See all")!.href, "http://fixture.test").searchParams.get("mode")).toBe("politics");
	await page.close();
	const nobody = await open("/commander", []);
	await nobody.settle(100);
	expect(nobody.text()).not.toContain("Where you can help");
	expect(nobody.sentTo("/opportunities")).toEqual([]);
});
