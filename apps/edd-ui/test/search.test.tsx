import { focusManager, notifyManager, QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createMemoryHistory, RouterProvider } from "@tanstack/react-router";
import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { carryDraft, decodeSearch, emptyDraft, encodeSearch, readDraft } from "../src/next/search-fields";
import { explorerSearch, sortRows, type Row } from "../src/next/search-columns";
import { patience } from "../src/next/private-reads";
import { roundDown } from "../src/next/search-api";
import { atmospheres, catalogStates, genera, minerals, modes, rawMaterials, stationServices } from "../src/next/search-modes";
import { starClasses } from "../src/next/explorer/stellar";
import { dashboardRouter } from "../src/next/shell";
import { ageText } from "../src/next/ui/time";
import { postOrigin } from "./next-fixtures";
import { words } from "../src/next/words";

patience.wait = 1;
const address = "18446744073709551615";
const market = "9007199254740993";
const commodityPath = "/v1/dashboard/search/galaxy/markets";
const stationPath = "/v1/dashboard/search/galaxy/stations";
const systemPath = "/v1/dashboard/search/galaxy/systems";
const explorationPath = "/v1/dashboard/search/galaxy/bodies";
const [commodities, stations, colonies, , systems, exploration, farming] = modes;
const materialsPath = "/v1/dashboard/search/galaxy/materials";
const days = (count: number) => new Date(Date.now() - count * 86_400_000 - 60_000).toISOString();

const stationRow = (name: string, fields: object = {}) => ({
	id: "7", name: `${name} Port`, type: "orbis", system: { address: "42", name: `${name} System`, position_ly: [1, 2, 3] },
	distance_ly: 12.345, arrival_ls: 320, pads: { small: 4, medium: 2, large: 1 }, largest_pad: "large",
	updated_at: days(1), docked_at: days(2), market_at: days(3), modules_at: null, ships_at: null, ...fields,
});
const marketRow = (name: string, fields: object = {}) =>
	stationRow(name, { commodity: "Gold", buy_price: 9000, sell_price: 0, supply: 500, demand: 0, ...fields });
const confirmed = {
	kind: "last_confirmed_commander", transport_gap: true,
	location: { system_name: "Fixture Reach", observation: { observed_at: days(2) } },
};

interface Call { path: string; method: string; body?: Record<string, unknown>; query: URLSearchParams }
interface Page {
	calls: Call[];
	/** The vocabularies whose names the page asked for. */
	terms: string[];
	client: QueryClient;
	router: ReturnType<typeof dashboardRouter>;
	all: <T extends Element = HTMLElement>(selector: string) => T[];
	get: <T extends Element = HTMLElement>(selector: string) => T;
	text: (selector: string) => string;
	waitFor: (condition: () => unknown) => Promise<void>;
	/** Fills in a field, or chooses one of its options. */
	set: (name: string, value: string) => Promise<void>;
	/** What a field holds, or which of its options is chosen. */
	value: (name: string) => string;
	type: (selector: string, value: string) => Promise<void>;
	click: (selector: string, text?: string) => Promise<void>;
	submit: () => Promise<void>;
	key: (selector: string, key: string) => Promise<void>;
}
type Reply = (call: Call) => Response | Promise<Response>;

async function page(path: string, reply: Reply, scenario: (page: Page) => Promise<void>, trusted = true) {
	const window = new Window({ url: `http://fixture.test${path}` });
	if (!trusted) window.localStorage.setItem("edda.readerToken", "synthetic-reader-credential-only");
	const calls: Call[] = [];
	const terms: string[] = [];
	const globals = {
		window, document: window.document, localStorage: window.localStorage, IS_REACT_ACT_ENVIRONMENT: true, scrollTo: () => {},
		fetch: async (target: string, init: RequestInit = {}) => {
			const url = new URL(target, "http://fixture.test");
			if (url.pathname === "/dashboard/session") return Response.json({ trusted_devices: trusted });
			if (init.method === "POST" && postOrigin(init, url.origin) !== url.origin) {
				return Response.json({ error: "dashboard_origin_refused" }, { status: 403 });
			}
			const call: Call = {
				path: url.pathname, method: init.method ?? "GET", query: url.searchParams,
				body: init.body ? JSON.parse(String(init.body)) : undefined,
			};
			if (url.pathname === "/v1/dashboard/search/galaxy/terms") {
				terms.push(String(call.body!.vocabulary));
				return Response.json({ terms: ["Gold", "Grid Beam"] });
			}
			if (url.pathname.startsWith("/v1/dashboard/search/") || url.searchParams.get("limit") === "50") calls.push(call);
			else if (url.pathname === "/v1/galaxy/systems" && !url.search) return Response.json({ error: "invalid_system_query" }, { status: 400 });
			else if (!url.pathname.startsWith("/v1/galaxy/system")) return new Response(null, { status: 404 });
			return reply(call);
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	notifyManager.setScheduler(queueMicrotask);
	const client = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
	const router = dashboardRouter(createMemoryHistory({ initialEntries: [path] }));
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const all = <T extends Element = HTMLElement>(selector: string) => [...mount.querySelectorAll<T>(selector)];
	const get = <T extends Element = HTMLElement>(selector: string) => {
		const found = mount.querySelector<T>(selector);
		if (!found) throw new Error(`Nothing matches ${selector}`);
		return found;
	};
	const type = (selector: string, value: string) => act(async () => {
		const field = get<HTMLInputElement>(selector);
		const owner = field.tagName === "SELECT" ? window.HTMLSelectElement : window.HTMLInputElement;
		Object.getOwnPropertyDescriptor(owner.prototype, "value")!.set!.call(field, value);
		field.dispatchEvent(new window.Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true }) as unknown as Event);
	});
	try {
		await act(async () => root.render(<QueryClientProvider client={client}><RouterProvider router={router} /></QueryClientProvider>));
		const waitFor: Page["waitFor"] = async condition => {
			const met = () => { try { return Boolean(condition()); } catch { return false; } };
			for (let attempt = 0; attempt < 150 && !met(); attempt++) await act(async () => { await Bun.sleep(10); });
			expect(Boolean(condition())).toBe(true);
		};
		await waitFor(() => !trusted || all(".search-form").length);
		await scenario({
			calls, terms, client, router, all, get, waitFor, type,
			text: selector => get(selector).textContent!.replace(/\s+/g, " ").trim(),
			set: (name, value) => {
				const option = all<HTMLInputElement>(`.search-form [type=radio][name="${name}"]`).find(radio => radio.value === value);
				return option ? act(async () => option.click()) : type(`.search-form [name="${name}"]`, value);
			},
			value: name => get<HTMLInputElement>(`.search-form :is([type=radio]:checked, :not([type=radio]))[name="${name}"]`).value,
			click: (selector, text) => act(async () => {
				const target = all(selector).find(element => text === undefined || element.textContent!.includes(text));
				if (!target) throw new Error(`Nothing to click at ${selector} ${text}`);
				target.click();
			}),
			submit: () => act(async () => get<HTMLButtonElement>(".search-submit").click()),
			key: (selector, key) => act(async () => {
				get(selector).dispatchEvent(new window.KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }) as unknown as Event);
			}),
		});
	} finally {
		await act(async () => root.unmount());
		client.clear();
		notifyManager.setScheduler(callback => setTimeout(callback, 0));
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else Reflect.deleteProperty(globalThis, key);
		}
		await window.happyDOM.close();
	}
}

const status = ".search-status";
/** The names of the results, which are the links to them, whether they are in a table or on cards. */
const names = ({ all }: Page) => all("tbody th, .search-card h3").map(title => title.querySelector("a")!.textContent);
/** The text of a part of the page by its title. */
const panel = ({ all }: Page, title: string) => all("section").find(section => section.querySelector("h2")?.textContent === title)?.textContent!.replace(/\s+/g, " ") ?? "";
/** The facts on the first card by their labels. */
const facts = ({ all }: Page, card = 0) => Object.fromEntries([...all(".search-card")[card].querySelectorAll("dl > div")].map(fact => [...fact.children].map(part => part.textContent!)) as [string, string][]);

test("option lists match the Rust lists", async () => {
	const source = await Bun.file(`${import.meta.dir}/../../../edd-domain/src/query.rs`).text();

	const lists = await Bun.file(`${import.meta.dir}/../../../edd-galaxy-model/src/vocabulary/lists.rs`).text();
	const classes = lists.match(/BODY_CLASS: Vocabulary =([^;]*);/)![1];
	const stars = [...classes.matchAll(/\(\s*(\d+),\s*"([^"]+)"/g)].filter(([, code]) => Number(code) < 64).map(match => match[2]);
	expect<string[]>([...starClasses].sort()).toEqual(stars.sort());
	const services = lists.match(/STATION_SERVICE: Vocabulary =([^;]*);/)![1];
	const key = (name: string) => name.toLowerCase().replace(/[^a-z\d]/g, "");
	const spellings = new Map([...services.matchAll(/\((?:\s*)(\d+),([^\]]*)\]/g)]
		.flatMap(([, code, names]) => [...names.matchAll(/"([^"]+)"/g)].map(name => [key(name[1]), code])));
	expect(spellings.size).toBeGreaterThan(60);
	expect(stationServices.filter(service => !spellings.has(key(service)))).toEqual([]);
	expect(new Set(stationServices.map(service => spellings.get(key(service)))).size).toBe(stationServices.length);
	const signals = lists.match(/BODY_SIGNAL: Vocabulary =([^;]*);/)![1];
	expect([...signals.matchAll(/\(\s*1\d\d,\s*"([^"]+)"/g)].map(match => match[1])).toEqual(genera.map(genus => genus.toLowerCase().replaceAll(" ", "_")));
	expect<string[]>([...signals.matchAll(/\(\s*(\d+),\s*"([^"]+)"/g)].filter(([, code]) => Number(code) >= 20 && Number(code) <= 32).map(match => match[2])).toEqual([...minerals]);
	const gases = new Set([...lists.match(/const ATMOSPHERES: &\[&\[&str\]\] = &\[([^;]*)\];/)![1].matchAll(/&\["([^"]+)"/g)].map(match => key(match[1])));
	expect(gases.size).toBeGreaterThan(15);
	expect(atmospheres.filter(name => name !== "none" && !gases.has(key(name.replace(/^(hot )?thin /, ""))))).toEqual([]);
	const report = await Bun.file(`${import.meta.dir}/../../../edd-galaxy-model/src/report.rs`).text();
	const materials = report.match(/pub const MATERIALS: \[&str; 25\] = \[([^\]]*)\]/)![1];
	expect([...materials.matchAll(/"([a-z]+)"/g)].map(match => match[1])).toEqual([...rawMaterials]);
	const catalog = await Bun.file(`${import.meta.dir}/../../../edd-galaxy-search/src/system/catalog.rs`).text();
	const states = catalog.match(/fn as_str\(self\)[^{]*\{([\s\S]*?)\n\t\}/)![1];
	expect([...states.matchAll(/=> "([a-z_]+)"/g)].map(match => match[1]).sort()).toEqual(Object.keys(catalogStates).sort());
});

test("a search survives the URL in every mode, and defaults and hidden fields stay out of it", () => {
	const router = dashboardRouter(createMemoryHistory());
	const { parseSearch, stringifySearch } = router.options as {
		parseSearch: (value: string) => Record<string, unknown>; stringifySearch: (value: Record<string, unknown>) => string;
	};
	for (const [mode, fields, url] of [
		[commodities, { commodity: "Low Temperature Diamonds", side: "sell", quantity: "512", min_demand: "20", min_pad: "large", sell_order: "distance",
			max_arrival_ls: "1000.5", max_age_days: "0.5", include_carriers: "false", radius_ly: "50", limit: "100", system: address },
		`?mode=commodities&side=sell&commodity=Low+Temperature+Diamonds&min_demand=20&quantity=512&sell_order=distance&radius_ly=50&min_pad=large&max_arrival_ls=1000.5&max_age_days=0.5&include_carriers=false&limit=100&system=${address}`],
		[commodities, { commodity: "true", min_stock: "0" }, "?mode=commodities&commodity=%22true%22&min_stock=0"],
		[stations, { services: "Refuel,Search and Rescue", include_carriers: "true" }, "?mode=stations&services=Refuel%2CSearch+and+Rescue&include_carriers=true"],
		[stations, { module: "Frame Shift Drive", module_class: "5", module_rating: "A", ship: "Anaconda", max_age_days: "7" },
			"?mode=stations&module=Frame+Shift+Drive&module_class=5&module_rating=A&ship=Anaconda&max_age_days=7"],
		[colonies, { supplies: "10", special: "0", must_have: "landable_rocky,life", claim_faction: "Synthetic Company", departure_power: "yuri_grom", home_system: "Aster", min_landable: "4", radius_ly: "150", system: address },
			`?mode=colonies&supplies=10&special=0&must_have=landable_rocky%2Clife&claim_faction=Synthetic+Company&departure_power=yuri_grom&radius_ly=150&home_system=Aster&min_landable=4&system=${address}`],
		[systems, { q: address }, `?mode=systems&q=%22${address}%22`],
		[systems, { star_classes: "K,DA", min_population: "1", max_population: "5000", allegiances: "Pilots Federation", min_bodies: "0", min_age_days: "30", radius_ly: "500", system: address },
		`?mode=systems&min_population=1&max_population=5000&min_bodies=0&min_age_days=30&radius_ly=500&star_classes=K%2CDA&allegiances=Pilots+Federation&system=${address}`],
		[systems, { catalog: "missing_bodies,undated", radius_ly: "50" }, "?mode=systems&catalog=missing_bodies%2Cundated&radius_ly=50"],
		[exploration, { kind: "biology", genus: "Brain Trees", include_unconfirmed: "true", max_gravity_g: "0.4" },
		"?mode=exploration&kind=biology&genus=Brain+Trees&include_unconfirmed=true&max_gravity_g=0.4"],
		[exploration, { kind: "hotspot", mineral: "void_opal" }, "?mode=exploration&kind=hotspot&mineral=void_opal"],
	] as const) {
		const draft = { ...emptyDraft(mode), ...fields };
		const search = stringifySearch(encodeSearch(mode, draft));
		expect(search).toBe(url);
		const read = decodeSearch(modes, parseSearch(search));
		expect([read.mode.id, read.draft, read.invalid]).toEqual([mode.id, draft, {}]);
		expect(stringifySearch(parseSearch(search))).toBe(url);
	}
	expect(encodeSearch(commodities, { ...emptyDraft(commodities), commodity: "Gold", quantity: "5", min_demand: "9", sell_order: "distance" }))
		.toEqual({ mode: "commodities", commodity: "Gold" });
	expect(decodeSearch(modes, {}).mode).toBe(commodities);
});

test("unusable URL values are reported instead of sent or dropped", () => {
	const invalid = (search: Record<string, unknown>) => Object.keys(decodeSearch(modes, search).invalid);
	expect(invalid({ commodity: "Gold", radius_ly: -5, min_stock: 1.5, side: "steal", include_carriers: "maybe", limit: 7, system: "007" }).sort())
		.toEqual(["include_carriers", "limit", "min_stock", "radius_ly", "side", "system"]);
	expect(invalid({ commodity: "Gold", radius_ly: 1e21 })).toEqual(["radius_ly"]);
	expect(invalid({ commodity: ["Gold", "Silver"], radius_ly: 100_001, max_age_days: 36_501, system: 18446744073709551616n.toString() }).sort())
		.toEqual(["commodity", "max_age_days", "radius_ly", "system"]);
	expect(invalid({ commodity: "!!" })).toEqual(["commodity"]);
	expect(invalid({ mode: "stations", services: "Repair,Moon Landing" })).toEqual(["services"]);
	expect(invalid({ mode: "treasure", commodity: "Gold" })).toEqual(["mode"]);
	expect(invalid({ mode: "systems", star_classes: "K5" })).toEqual(["star_classes"]);
	expect(invalid({ mode: "systems", catalog: "unvisited" })).toEqual(["catalog"]);
	expect(invalid({ mode: "systems", min_population: 2, max_population: 1, min_bodies: 3, max_bodies: 3, min_age_days: 9, max_age_days: 8 })).toEqual(["max_population", "max_age_days"]);
	// Parameters of the other side or mode do not apply.
	expect(invalid({ commodity: "Gold", min_demand: -1, services: "Moon Landing" })).toEqual([]);
	expect(decodeSearch(modes, { commodity: "Gold", radius_ly: -5 }).draft.radius_ly).toBe("-5");
});

test("handwritten links keep search text as written and small numbers survive", () => {
	const { parseSearch, stringifySearch } = dashboardRouter(createMemoryHistory()).options as {
		parseSearch: (value: string) => Record<string, unknown>; stringifySearch: (value: Record<string, unknown>) => string;
	};
	const read = (url: string) => decodeSearch(modes, parseSearch(url));
	expect(read("?commodity=1e3").draft.commodity).toBe("1e3");
	expect(read("?commodity=null").draft.commodity).toBe("null");
	expect(read("?mode=stations&name=007").draft.name).toBe("007");
	expect(read(`?mode=systems&q=${address}`).draft.q).toBe(address);
	expect(Object.keys(read("?commodity=Gold&commodity=Silver").invalid)).toEqual(["commodity"]);
	const small = read(stringifySearch(encodeSearch(commodities, { ...emptyDraft(commodities), commodity: "Gold", radius_ly: "0.0000001" })));
	expect(small.invalid).toEqual({});
	expect(readDraft(commodities, small.draft).values.radius_ly).toBe(1e-7);
});

test("each mode builds the request its route accepts", () => {
	const request = (mode: typeof commodities, draft: Record<string, string>, center?: [number, number, number]) =>
		mode.request(readDraft(mode, { ...emptyDraft(mode), ...draft }).values, center);
	expect(request(commodities, { commodity: " Gold " })).toEqual({ path: commodityPath, body: { radius_ly: 100, limit: 20, filter: {
		commodity: "Gold", side: "buy", min_quantity: 1, order: "distance", station: { include_carriers: true },
	} } });
	expect(request(commodities, {
		commodity: "Gold", side: "sell", min_stock: "40", min_demand: "30", quantity: "512", radius_ly: "", min_pad: "medium", buy_order: "distance",
		max_arrival_ls: "0", max_age_days: "1.51", include_carriers: "false", limit: "50",
	}, [1, -2, 3.5])).toEqual({ path: commodityPath, body: { radius_ly: 100, limit: 50, center: [1, -2, 3.5], filter: {
		commodity: "Gold", side: "sell", min_quantity: 30, order: "price", max_market_age_hours: 37,
		station: { include_carriers: false, min_pad: "medium", max_arrival_ls: 0 },
	} } });
	expect(request(commodities, { commodity: "Gold", min_stock: "0", buy_order: "price" }).body!.filter).toMatchObject({ min_quantity: 0, order: "price" });
	expect(request(stations, { services: "Repair,Refuel", min_pad: "large", module_class: "5" }, [0, 0, 0])).toEqual({ path: stationPath, body: {
		radius_ly: 100, limit: 20, center: [0, 0, 0], filter: { services: ["Refuel", "Repair"], min_pad: "large", include_carriers: false },
	} });
	expect(request(stations, { module: "Fuel Scoop", module_class: "0", module_rating: "B", ship: "Python", max_age_days: "2" }).body!.filter).toEqual({
		modules: [{ name: "Fuel Scoop", class: 0, rating: "B" }], ships: ["Python"], max_age_hours: 48, include_carriers: false,
	});
	expect(["space", "surface"].map(where => (request(stations, { where }).body!.filter as { surface: boolean }).surface)).toEqual([false, true]);
	expect(request(stations, {}).body!.filter).not.toHaveProperty("surface");
	expect(request(stations, { name: "Fixture", material_trader: "raw" }).body!.filter).toEqual({ name: "Fixture", material_trader: "raw", include_carriers: false });
	// The form hides the cutoffs of another kind, so switching kinds must not send them.
	const everything = { genus: "Stratum", include_unconfirmed: "true", min_bio_count: "2", max_gravity_g: "0.5", atmosphere: "thin ammonia", min_value: "900000", sort: "value", landable_only: "true", max_age_days: "1" };
	const bodies = (filter: object) => ({ path: explorationPath, body: { radius_ly: 100, limit: 20, filter } });
	for (const [kind, filter] of [
		["first_footfall", { no_footfall: true }],
		["value", { min_value_cr: 900_000, order: "value", landable: true }],
		["biology", {
			signals: [{ name: "Stratum", include_unconfirmed: true }, { name: "biological", min_count: 2 }],
			max_gravity_g: 0.5, atmospheres: ["thin ammonia"], landable: true,
		}],
	] as const) expect(request(exploration, { ...everything, kind })).toEqual(bodies({ ...filter, max_age_hours: 24 }));
	expect(request(exploration, {})).toEqual(bodies({ no_footfall: true }));
	expect(request(exploration, { kind: "value" })).toEqual(bodies({ min_value_cr: 0, order: "distance" }));
	expect(request(exploration, { ...everything, kind: "class", body_class: "water_world" })).toEqual(bodies({ classes: ["water_world"], order: "value", landable: true, max_age_hours: 24 }));
	expect(request(exploration, { ...everything, kind: "hotspot", mineral: "painite" })).toEqual(bodies({ signals: [{ name: "painite" }], max_age_hours: 24 }));
	expect(request(exploration, { kind: "class" })).toEqual(bodies({ classes: ["earth_like"], order: "distance" }));
	for (const [fields, signals] of [
		[{}, [{ name: "biological" }]],
		[{ min_bio_count: "3" }, [{ name: "biological", min_count: 3 }]],
		[{ genus: "Brain Trees" }, [{ name: "Brain Trees" }]],
	] as const) expect(request(exploration, { kind: "biology", ...fields })).toEqual(bodies({ signals }));
	expect(request(systems, { survey: "footfall", min_leads: "3", acquisition_power: "arissa_lavigny_duval" }).body!.filter).toEqual({
		survey: "footfall", acquisition_power: "arissa_lavigny_duval", bodies: [{ like: { no_footfall: true }, min_count: 3 }],
	});
	expect(request(systems, { survey: "scanned_only" }).body!.filter).toEqual({ survey: "scanned_only" });
	expect(request(systems, { survey: "", min_leads: "9" }).body!.filter).toEqual({});
	expect(request(systems, { catalog: "undated,no_total,missing_bodies", survey: "overview" }).body!.filter)
		.toEqual({ catalog: ["missing_bodies", "no_total", "undated"], survey: "overview" });
	// Without a radius the API decides: no bound for a name, 100 ly otherwise.
	expect(request(systems, { q: "Col 285 & more" })).toEqual({ path: systemPath, body: { limit: 20, filter: { name_prefix: "Col 285 & more" } } });
	expect(request(systems, {
		star_classes: "neutron_star,K", min_population: "0", max_population: "0", allegiances: "Empire,Alliance", min_bodies: "4", max_bodies: "9",
		min_age_days: "0.55", max_age_days: "30.01", radius_ly: "250", limit: "100",
	}, [0, 1, 2])).toEqual({ path: systemPath, body: {
		radius_ly: 250, limit: 100, center: [0, 1, 2],
		filter: {
			star_classes: ["K", "neutron_star"], min_population: 0, max_population: 0, allegiances: ["Alliance", "Empire"], min_bodies: 4, max_bodies: 9,
			min_age_hours: 13, max_age_hours: 721,
		},
	} });
});

test("switching modes keeps the center and the fields both modes declare", () => {
	const draft = { ...emptyDraft(commodities), commodity: "Gold", radius_ly: "40", min_pad: "large", include_carriers: "true", system: "42" };
	expect(carryDraft(commodities, stations, draft)).toEqual({ ...emptyDraft(stations), radius_ly: "40", min_pad: "large", system: "42" });
	expect(carryDraft(commodities, systems, draft)).toEqual({ ...emptyDraft(systems), system: "42" });
});

test("sorting keeps ties in the API's order and unknown values last both ways", () => {
	const column = (key: string) => stations.columns({}).find(candidate => candidate.id === key)!;
	const rows: Row[] = [
		{ system_address: "1", station_name: "Port 10", distance_to_arrival_ls: null },
		{ system_address: "2", station_name: "port 9", distance_to_arrival_ls: 30, largest_pad: "small" },
		{ system_address: "3", station_name: null, distance_to_arrival_ls: 0, largest_pad: "large", pad_inferred: true },
		{ system_address: "4", station_name: "Port 2", distance_to_arrival_ls: 30, observed: "0001-01-01T00:00:00Z" },
	];
	const order = (key: string, descending: boolean) => sortRows(rows, column(key), descending).map(row => row.system_address).join("");
	expect([order("arrival", false), order("arrival", true)]).toEqual(["3241", "2431"]);
	expect([order("station", false), order("station", true)]).toEqual(["4213", "1243"]);
	expect([order("pad", false), order("pad", true)]).toEqual(["2314", "3214"]);
	expect(order("observed", false)).toBe("1234");
});

test("a complete link searches near the commander, shows every fact and sorts on request", async () => {
	const rows = [
		marketRow("Near", { id: market, system: { address, name: "Near System", position_ly: [1.25, -2, 3] }, distance_ly: 1 }),
		marketRow("Cheap", { id: "8", distance_ly: 5, supply: 1_200_000, buy_price: 100, market_at: "0001-01-01T00:00:00Z",
			pads: { small: null, medium: null, large: null }, largest_pad: "medium" }),
		marketRow("Bare", { id: "9", type: null, distance_ly: 9, supply: 3, pads: { small: null, medium: null, large: null }, largest_pad: null, arrival_ls: null }),
	];
	const payload = JSON.stringify({ rows, search_complete: true, searched_radius_ly: 9, center_context: confirmed });
	await page("/search?mode=commodities&commodity=Gold", () => new Response(payload), async fixture => {
		const { all, get, calls, click, text, waitFor } = fixture;
		await waitFor(() => all("tbody tr").length === 3);
		expect(calls).toHaveLength(1);
		expect(calls[0]).toMatchObject({ path: commodityPath, method: "POST", body: { filter: { commodity: "Gold", side: "buy" } } });
		expect(calls[0].body).not.toHaveProperty("center");
		expect(text(status)).toBe("3 markets found. Nearest first.Centered on your last confirmed position, Fixture Reach (seen 2 days ago). Some journal data is missing, so you may have moved since.");
		expect(text(".search-coverage")).toContain("Based on what players have reported.");
		const cells = all("tbody tr").map(row => [...row.children].map(cell => cell.textContent));
		expect(cells[0]).toEqual(["Near PortOrbis starport", "Near SystemOn the map", "9,000 Cr", "500 t", "1 ly", "Large", "320 ls", "3 days ago"]);
		expect(cells[1]).toEqual(["Cheap PortOrbis starport", "Cheap SystemOn the map", "Lowest100 Cr", "1,200,000 t", "5 ly", "MediumBy its type", "320 ls", "Unknown"]);
		expect(cells[2]).toEqual(["Bare PortKind unknown", "Bare SystemOn the map", "9,000 Cr", "3 t", "9 ly", "Unknown", "Unknown", "3 days ago"]);
		expect(all("tbody tr:first-child a").map(link => [link.getAttribute("href"), link.getAttribute("aria-label")])).toEqual([
			[`/station/${market}`, null], [`/system/${address}`, null], [`/explorer?t=1.3%2C-2%2C3&d=60&system=${address}`, "Show Near System on the galaxy map"],
		]);
		const sorted = () => all("th[aria-sort]").map(cell => [cell.textContent, cell.getAttribute("aria-sort")]);
		expect(sorted()).toEqual([["Distance", "ascending"]]);
		await click("thead button", "Buy price");
		expect(names(fixture)).toEqual(["Cheap Port", "Near Port", "Bare Port"]);
		expect(sorted()).toEqual([["Buy price", "ascending"]]);
		await click("thead button", "Buy price");
		expect(names(fixture)).toEqual(["Near Port", "Bare Port", "Cheap Port"]);
		expect(sorted()).toEqual([["Buy price", "descending"]]);
		await click("thead button", "Stock");
		expect(names(fixture)).toEqual(["Cheap Port", "Near Port", "Bare Port"]);
		expect(get('nav[aria-label="Dashboard"] a[href="/search"]').getAttribute("aria-current")).toBe("page");
		expect(calls).toHaveLength(1);
	});
});

test("typing does not search; submitting does, and back, forward and links restore each search", async () => {
	const empty = () => Response.json({ rows: [], center_context: confirmed });
	await page("/search", empty, async ({ all, get, calls, click, router, set, submit, text, value, waitFor }) => {
		expect(text(status)).toBe("");
		expect(all(".search-modes a").map(tab => [tab.textContent, tab.getAttribute("aria-current")]))
			.toEqual([["Commodities", "page"], ["Ports", null], ["Colonization", null], ["Politics", null], ["Systems", null], ["Exploration", null], ["Material farming", null]]);
		await submit();
		expect(text(".search-problem")).toBe("Enter a value.");
		expect(document.activeElement).toBe(get('[name="commodity"]'));
		expect(get('[name="commodity"]').getAttribute("aria-invalid")).toBe("true");
		await set("commodity", "Gold");
		expect(all(".search-problem")).toHaveLength(0);
		await set("radius_ly", "wide");
		await submit();
		expect(text(".search-problem")).toBe("Enter a number from 0 to 100,000.");
		await set("radius_ly", "25");
		expect(calls).toHaveLength(0);
		await submit();
		await waitFor(() => text(status).startsWith("No matches."));
		expect(router.history.location.href).toBe("/search?mode=commodities&commodity=Gold&radius_ly=25");
		expect(all("table")).toHaveLength(0);
		expect(calls).toHaveLength(1);
		// Submitting an unchanged form runs the search again.
		await submit();
		await waitFor(() => calls.length === 2);

		await set("side", "sell");
		expect(all('[name="min_stock"]')).toHaveLength(0);
		await set("quantity", "64");
		await submit();
		await waitFor(() => calls.length === 3);
		expect(calls[2].body).toMatchObject({ radius_ly: 25, filter: { side: "sell", min_quantity: 1 } });
		await act(async () => router.history.back());
		await waitFor(() => value("side") === "buy");
		await waitFor(() => text(status).startsWith("No matches."));
		await act(async () => router.history.forward());
		await waitFor(() => value("side") === "sell");
		expect(get<HTMLInputElement>('[name="quantity"]').value).toBe("64");
		expect(calls).toHaveLength(3);

		await click(".search-modes a", "Ports");
		await waitFor(() => all('[name="services"]').length === stationServices.length);
		expect(router.history.location.href).toBe("/search?mode=stations&radius_ly=25");
		// Every station will do until something is asked for.
		await waitFor(() => calls.length === 4);
		for (const service of ["Repair", "Refuel"]) await click(".search-options label", service);
		await submit();
		await waitFor(() => calls.length === 5);
		expect(calls[4]).toMatchObject({ path: stationPath, body: { radius_ly: 25, filter: { services: ["Refuel", "Repair"], include_carriers: false } } });
		expect(router.history.location.href).toBe("/search?mode=stations&services=Refuel%2CRepair&radius_ly=25");
	});
});

test("names are typed one after the other, and one that was not added yet counts too", async () => {
	const found = { address: "9", name: "Target", distance_ly: 2, position_ly: [1, 2, 3], score: 50, certainty: "possible", outdated: false, reported_at: "2026-03-04T00:00:00Z", helps: [{ type: "faction", name: "Red" }], hinders: [], actions: ["missions"] };
	const rows = [{ ...found, kind: "retreat", why: { faction: "Red", influence_percent: 2, change_in_a_week: null, state: "active" } }, { ...found, kind: "conflict", score: 80, why: { conflict: "war", status: "pending", work_for: { faction: "Red", days_won: 0, stake: null }, against: null, is_about_control: false } }];
	await page("/search?mode=politics", () => Response.json({ rows, search_complete: true, searched_radius_ly: 100 }), async ({ all, calls, click, get, key, router, set, submit, text, value, waitFor }) => {
		expect(text(".search-found")).toContain("Whom do you support or oppose?");
		await submit();
		expect(text(".search-problem")).toBe("Name somebody that you support or oppose.");
		expect(document.activeElement).toBe(get('[name="support"]'));
		// A name on the other side is enough.
		await set("oppose", "Blue");
		expect(all(".search-problem")).toHaveLength(0);
		await set("support", "Red");
		await key('[name="support"]', "Enter");
		expect([value("support"), all(".search-names li").map(item => item.textContent)]).toEqual(["", ["Remove Red faction"]]);
		await set("support", "Aisling Duval");
		await click(".search-add");
		await set("support", "Empire");
		await click(".search-names li button", "Remove Red faction");
		await submit();
		await waitFor(() => calls.length === 1);
		expect(calls[0]).toMatchObject({ path: "/v1/dashboard/search/galaxy/opportunities", body: { filter: {
			support: { powers: ["aisling_duval"], superpowers: ["empire"], factions: [] }, oppose: { powers: [], superpowers: [], factions: ["Blue"] },
		} } });
		expect(router.history.location.href).toBe("/search?mode=politics&support=Aisling+Duval%3BEmpire%3B&oppose=Blue%3B");
		// Both are in the same system, the more urgent one first.
		await waitFor(() => all(".search-card").length === 2);
		expect(all(".search-card header").map(header => header.textContent)).toEqual([expect.stringContaining("War"), expect.stringContaining("Retreat")]);
	});
});

test("a search for politics says how far each part of it got", async () => {
	const answer = { rows: [], search_complete: false, searched_radius_ly: 0, powers_radius_ly: 100, factions_radius_ly: 0 };
	await page("/search?mode=politics&support=Aisling+Duval%3BRed%3B&radius_ly=100", () => Response.json(answer), async ({ text, waitFor }) => {
		await waitFor(() => text(status).includes("ran out of time"));
		expect(text(status)).toContain("Powers were compared within 100 ly, minor factions nowhere yet. Nothing is known farther out.");
		expect(text(status)).not.toContain("Coverage was not established");
	});
});

test("a search that is to be repeated waits until someone looks at the window", async () => {
	let asked = 0;
	try {
		await page("/search?mode=commodities&commodity=Gold", () => {
			// The window goes to the background while the server is still thinking.
			if (asked++) return Response.json({ rows: [], center_context: confirmed });
			focusManager.setFocused(false);
			return new Response(JSON.stringify({ error: "galaxy_query_busy" }), { status: 503 });
		}, async ({ text, waitFor }) => {
			await waitFor(() => asked === 1);
			await act(async () => { await Bun.sleep(30); });
			expect(text(status)).toBe("Searching…");
			expect(asked).toBe(1);
			await act(async () => focusManager.setFocused(true));
			await waitFor(() => text(status).startsWith("No matches."));
		});
	} finally {
		focusManager.setFocused(undefined);
	}
});

test("an unusable link explains itself and waits for a corrected search", async () => {
	await page("/search?mode=commodities&commodity=Gold&radius_ly=-5&side=steal", () => Response.json({ results: [] }), async ({ calls, get, set, submit, text, waitFor }) => {
		expect(text('.search-form [role="alert"]')).toContain("Some values cannot be used.");
		expect(get<HTMLInputElement>('[name="radius_ly"]').value).toBe("-5");
		expect(calls).toHaveLength(0);
		await set("radius_ly", "10");
		await submit();
		await waitFor(() => calls.length === 1);
		expect(calls[0].body).toMatchObject({ radius_ly: 10, filter: { side: "buy" } });
	});
	await page("/search?mode=treasure&commodity=Gold", () => Response.json({ results: [] }), async ({ calls, text }) => {
		expect(text('.search-form [role="alert"]')).toContain("does not have that search");
		expect(calls).toHaveLength(0);
	});
});

test("a linked center is looked up by its full address before the search runs", async () => {
	const lookup = Promise.withResolvers<Response>();
	await page(`/search?mode=stations&services=Repair&system=${address}`, call => {
		if (call.path === `/v1/galaxy/system/${address}`) return lookup.promise;
		return Response.json({ rows: [stationRow("Near", { docked_at: days(1), updated_at: days(0) })], center_context: { kind: "explicit_coordinates" } });
	}, async ({ all, calls, router, text, waitFor }) => {
		expect(text(status)).toBe("Looking up the center system…");
		expect(calls).toHaveLength(0);
		await act(async () => lookup.resolve(Response.json({ address, name: "Far Reach", position_ly: [1.5, -2, 3], updated_at: null })));
		await waitFor(() => all("tbody tr").length === 1);
		expect(calls[0].body!.center).toEqual([1.5, -2, 3]);
		expect(text(status)).toBe("1 port found. Nearest first.Centered on Far Reach.");
		expect(text(".search-center")).toContain("Far Reach");
		// The age is the service list's, not another fact's.
		expect(text("tbody tr td:last-child")).toBe("1 day ago");
		expect(router.history.location.href).toBe(`/search?mode=stations&services=Repair&system=${address}`);
	});
});

test("an unknown position asks for a center, and a chosen system supplies it", async () => {
	await page("/search?commodity=Gold", call => {
		if (call.path === "/v1/galaxy/systems") return Response.json({ systems: [
			{ address, name: "Aster", position_ly: [10, 20, -30], updated_at: null }, { address: "5", name: "Aster Void", position_ly: [0, 0, 0], updated_at: null },
		], search_complete: true });
		return call.body?.center ? Response.json({ results: [], center_context: { kind: "explicit_coordinates" } }) :
			Response.json({ error: "center_unavailable: no confirmed commander coordinates; supply center" }, { status: 409 });
	}, async ({ all, calls, click, key, router, submit, text, type, waitFor }) => {
		await waitFor(() => text(status) !== "Searching…");
		expect(text(status)).toBe("Your position is unknown. Choose a center system, then search again.");
		const picker = '.search-center [role="combobox"]';
		await type(picker, "Ast");
		// Enter before results arrive must not submit the form.
		await key(picker, "Enter");
		await waitFor(() => all('.search-center [role="option"]').length === 2);
		expect(calls).toHaveLength(1);
		await key(picker, "Enter");
		expect(text(".search-center p")).toContain("Aster");
		expect(router.history.location.pathname).toBe("/search");
		expect(calls).toHaveLength(1);
		await submit();
		await waitFor(() => calls.length === 2);
		expect(calls[1].body!.center).toEqual([10, 20, -30]);
		expect(router.history.location.href).toBe(`/search?mode=commodities&commodity=Gold&system=${address}`);
		await waitFor(() => text(status).endsWith("Centered on Aster."));
		await type(picker, "Aster V");
		await waitFor(() => all('.search-center [role="option"]').length === 2);
		await key(picker, "ArrowDown");
		await key(picker, "Enter");
		expect(text(".search-center p")).toContain("Aster Void");
		await click(".search-center button", "Use my position");
		expect(text(".search-center p")).toBe("Your last confirmed position");
	});
});

test("each failure has its own message and next step", async () => {
	for (const [code, error, message, retry] of [
		[400, "invalid_system_query", "This search did not work. Check the values", false],
		[403, "dashboard_origin_refused", "You may not search from here. Open Eddington at its usual address", false],
		[404, undefined, "This search is not available yet. The server needs an update", false],
		[429, undefined, "Search is busy. Other searches are still running.", true],
		[503, "galaxy_query_busy", "Search is busy. Other searches are still running.", true],
		[503, "galaxy_query_timeout", "The search timed out. Try a smaller radius", true],
		[503, "galaxy_query_unavailable", "Search is unavailable. The server did not answer", true],
		[503, "typed_galaxy_unavailable", "The galaxy is not ready yet.", true],
		[502, "upstream_unavailable", "Search is unavailable.", true],
	] as const) {
		let fail = true;
		await page("/search?commodity=Gold", () => fail ? error ? Response.json({ error }, { status: code }) : new Response(null, { status: code }) : Response.json({ results: [] }),
			async ({ all, calls, click, text, waitFor }) => {
				await waitFor(() => text(status) && text(status) !== "Searching…");
				expect(text(status)).toStartWith(message);
				expect(all("table")).toHaveLength(0);
				expect(text(".search-coverage")).toContain("players have reported");
				expect(all(`${status} button`)).toHaveLength(retry ? 1 : 0);
				// A busy server is asked again before the page says so. Anything else is asked once.
				const asked = message.startsWith("Search is busy") ? 4 : 1;
				expect(calls).toHaveLength(asked);
				if (!retry) return;
				fail = false;
				await click(`${status} button`);
				await waitFor(() => text(status).startsWith("No matches."));
				expect(calls).toHaveLength(asked + 1);
			});
	}
	await page("/search?commodity=Gold", () => { throw new TypeError("network"); }, async ({ text, waitFor }) => {
		await waitFor(() => text(status).startsWith("Search is unavailable."));
	});
});

test("a name that the API does not know is explained in its words", async () => {
	await page("/search?commodity=Golld", () => Response.json({ error: "refused", detail: 'unknown commodity "Golld"' }, { status: 400 }), async ({ all, text, waitFor }) => {
		await waitFor(() => text(status).startsWith("This search did not work"));
		expect(text(status)).toBe('This search did not work. Unknown commodity "Golld".');
		expect(all(`${status} button`)).toHaveLength(0);
	});
});

test("a module or ship shows when its list was seen, and the form suggests names", async () => {
	const rows = [
		stationRow("Near", { modules_at: days(4), ships_at: days(9) }),
		stationRow("Moving", { id: "8", type: "fleet_carrier", largest_pad: "large", pads: { small: null, medium: null, large: null }, modules_at: days(5) }),
	];
	await page("/search?mode=stations&module=Fuel+Scoop&module_class=5&ship=Python", () => Response.json({ rows, search_complete: true, center_context: confirmed }), async ({ all, calls, get, set, submit, terms, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 2);
		expect(calls[0].body!.filter).toMatchObject({ modules: [{ name: "Fuel Scoop", class: 5 }], ships: ["Python"] });
		expect(all("thead th").map(cell => cell.textContent).slice(-2)).toEqual(["Outfitting reported", "Shipyard reported"]);
		expect(all("tbody tr").map(row => [...row.children].map(cell => cell.textContent))).toEqual([
			["Near PortOrbis starport", "Near SystemOn the map", "12.3 ly", "Large", "320 ls", "4 days ago", "9 days ago"],
			["Moving PortFleet carrier", "Moving SystemOn the map", "12.3 ly", "LargeBy its type", "320 ls", "5 days ago", "Unknown"],
		]);
		expect([...terms].sort()).toEqual(["module", "ship"]);
		const names = get('[name="module"]').getAttribute("list")!;
		expect([...document.getElementById(names)!.children].map(option => option.getAttribute("value"))).toEqual(["Gold", "Grid Beam"]);
		// The class and rating belong to a module.
		await set("module", "");
		expect(all('[name="module_class"], [name="module_rating"]')).toHaveLength(0);
		await set("ship", "");
		await submit();
		await waitFor(() => calls.length === 2 && text(status).startsWith("2 ports"));
		expect(calls[1].body!.filter).toEqual({ include_carriers: false });
		expect(all("thead th").at(-1)!.textContent).toBe("Reported");
	});
});

test("a sale in order of price shows whether demand covers the cargo", async () => {
	const rows = [marketRow("Rich", { sell_price: 60_000, demand: 700 }), marketRow("Poor", { id: "8", sell_price: 50_000, demand: 100 })];
	await page("/search?commodity=Gold&side=sell&quantity=512&radius_ly=500", () => Response.json({
		rows, search_complete: false, searched_radius_ly: 130.04, center_context: confirmed,
	}), async ({ all, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 2);
		expect(text(status)).toStartWith("Searched only 130 of 500 ly. The search ran out of time, so nothing is known farther out.2 markets found within 130 ly. Highest price first. Only that area was compared, so there may be better ones farther out.");
		expect(all("tbody tr").map(row => [...row.children].slice(2, 5).map(cell => cell.textContent))).toEqual([["Highest60,000 Cr", "700 t", "Yes"], ["50,000 Cr", "100 t", "No"]]);
	});
	expect(commodities.order({ side: "buy", buy_order: "price" }).text).toBe("Lowest price first.");
	expect(words("settlement")).toBe("Settlement");
});

test("a refused reader token returns to the token prompt", async () => {
	await page("/search?commodity=Gold", () => new Response(null, { status: 401 }), async ({ all, waitFor, text }) => {
		await waitFor(() => all('[role="alert"]').length);
		expect(text('[role="alert"]')).toBe("Reader authentication was refused. Enter a valid reader token to reconnect.");
		expect(all(".search-form")).toHaveLength(0);
	}, false);
});

test("systems show the facts behind each cutoff, and a search that stopped early says how far it reached", async () => {
	const reply = (fields: object) => () => Response.json({ center_context: confirmed, ...fields });
	await page("/search?mode=systems&star_classes=K&min_population=1", reply({
		search_complete: false, searched_radius_ly: 41.26,
		rows: [
			{ address, name: "Aster", position_ly: [1, 2, 3], distance_ly: 3.74, star_class: "K", body_count: 12, population: 45000, allegiance: "pilots_federation", updated_at: days(400) },
			{ address: "6", name: null, position_ly: [9, 0, 0], distance_ly: 9, star_class: "K_giant", body_count: null, population: 1, allegiance: null, updated_at: null },
		],
	}), async ({ all, calls, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 2);
		expect(calls[0]).toMatchObject({ path: systemPath, body: { filter: { star_classes: ["K"], min_population: 1 } } });
		expect(text(status)).toStartWith("Searched only 41.2 of 100 ly. The search ran out of time, so nothing is known farther out.2 systems found within 41.2 ly. Nearest first.Centered on your last");
		expect(all("tbody tr").map(row => [...row.children].map(cell => cell.textContent))).toEqual([
			["AsterOn the map", "3.7 ly", "K star", "12", "45,000", "Pilots federation", "1 year ago"],
			["Unnamed systemOn the map", "9 ly", "K giant", "Unknown", "1", "Unknown", "Unknown"],
		]);
	});
	await page("/search?mode=systems&q=Nowhere", reply({ search_complete: true, searched_radius_ly: 100_000, rows: [] }), async ({ text, waitFor }) => {
		await waitFor(() => text(status).startsWith("No matches."));
		expect(text(status)).not.toContain("ran out of time");
		expect(text(status)).toContain("unknown values never match");
	});
});

const stopped = (radius: number | null | undefined, rows: object[] = []) => ({ rows, search_complete: false, searched_radius_ly: radius, center_context: confirmed });
const recovery = ".search-recovery";
const chips = ({ all }: Page) => all(`${recovery} [aria-pressed]`).map(chip => [chip.textContent, chip.getAttribute("aria-pressed")]);

test("a covered radius is never rounded up", () => {
	expect(roundDown(0)).toBe(0);
	expect(roundDown(0.29999999999999993)).toBeLessThanOrEqual(0.29999999999999993);
	expect([482, 481.96, 482.04, 99.99, 1, 0.999, 0.046, 0.0000001].map(roundDown)).toEqual([482, 481.9, 482, 99.9, 1, 0.99, 0.046, 0.0000001]);
});

test("a search that stopped early leads with the area it covered and never suggests a wider one", async () => {
	const url = "/search?commodity=Gold&side=sell&radius_ly=10000&min_pad=large";
	await page(url, () => Response.json(stopped(482, [marketRow("Rich", { sell_price: 60_000 })])), async fixture => {
		await fixture.waitFor(() => fixture.all("tbody tr").length === 1);
		expect(fixture.text(status)).toStartWith("Searched only 482 of 10,000 ly. The search ran out of time, so nothing is known farther out." +
			"1 market found within 482 ly. Highest price first. Only that area was compared, so there may be better ones farther out.Centered on");
		expect(chips(fixture)).toEqual([["Search only within 482 ly", "false"], ["Order by nearest first", "false"]]);
		expect(fixture.text("main")).not.toMatch(/larger|wider/);
	});
	await page(url, () => Response.json(stopped(482.96)), async fixture => {
		await fixture.waitFor(() => fixture.text(status).startsWith("Searched only 482.9 of 10,000 ly."));
		expect(fixture.text(status)).toContain("No matches within 482.9 ly.");
		// No order brings up a market where there is none.
		expect(chips(fixture)).toEqual([["Search only within 482.9 ly", "false"]]);
		expect(fixture.text("main")).not.toMatch(/larger|wider|No matches\./);
	});
	for (const [radius, reason] of [[0, "before it finished any part of the 10,000 ly."], [null, "does not say how far it got."], [undefined, "does not say how far it got."]] as const) {
		for (const rows of [[], [marketRow("Rich")]]) await page(url, () => Response.json(stopped(radius, rows)), async fixture => {
			await fixture.waitFor(() => fixture.text(status).startsWith("Coverage was not established."));
			expect(fixture.text(status)).toContain(reason);
			expect(fixture.text(status)).toContain(rows.length ? "1 market found. Highest price first. Nearer or better ones may be missing." : "there may be matches at any distance.");
			expect(fixture.text(status)).not.toMatch(/larger|wider|No matches|within \d/);
			expect(chips(fixture)).toEqual([["Search only within 10 ly", "false"], ["Order by nearest first", "false"]]);
			await fixture.click(`${recovery} button`, "Try the same search again");
			await fixture.waitFor(() => fixture.calls.length === 2);
			expect(fixture.calls[1].body).toEqual(fixture.calls[0].body!);
			expect(document.activeElement).toBe(fixture.get(".search-found"));
		});
	}
	// A name is looked for everywhere, and other searches of systems within 100 ly.
	for (const [query, asked] of [["q=Nowhere", "Searched only 482 ly."], ["min_population=1", "Searched only 82 of 100 ly."]] as const) {
		await page(`/search?mode=systems&${query}`, () => Response.json(stopped(query.startsWith("q") ? 482 : 82)), async ({ text, waitFor }) => {
			await waitFor(() => text(status).startsWith(asked));
			expect(text(status)).toContain("unknown values never match");
		});
	}
});

test("a complete search does not mention coverage, even if the nearest filled the list early", async () => {
	const rows = Array.from({ length: 20 }, (_, index) => marketRow(`Market ${index}`, { id: String(index) }));
	for (const [found, said] of [[rows, "20 markets found. Nearest first. There may be more."], [[], "No matches. Try a larger radius and looser limits."]] as const) {
		await page("/search?commodity=Gold&radius_ly=10000", () => Response.json({ rows: found, search_complete: true, searched_radius_ly: 16, center_context: confirmed }), async ({ all, text, waitFor }) => {
			await waitFor(() => text(status).startsWith(said));
			expect(text(status)).not.toMatch(/16|ran out|Coverage/);
			expect(all(recovery)).toHaveLength(0);
		});
	}
});

test("changes after a stopped search only fill in the form until the search is asked for", async () => {
	await page(`/search?commodity=Gold&side=sell&radius_ly=10000&min_pad=large&system=${address}`, call => call.path.startsWith("/v1/galaxy/system/") ?
		Response.json({ address, name: "Far Reach", position_ly: [1, 2, 3], updated_at: null }) :
		Response.json(call.body!.radius_ly === 482 ? { rows: [marketRow("Near")], search_complete: true, searched_radius_ly: 482 } : stopped(482, [marketRow("Rich")])), async fixture => {
		const { all, calls, click, get, text, value, waitFor } = fixture;
		await waitFor(() => all("tbody tr").length === 1);
		// The buttons stay out of what is read out with each change.
		expect(all(`${status} [aria-pressed]`)).toHaveLength(0);
		await click(`${recovery} button`, "Order by nearest first");
		await click(`${recovery} button`, "Search only within 482 ly");
		expect(chips(fixture).map(([, pressed]) => pressed)).toEqual(["true", "true"]);
		expect([value("radius_ly"), value("sell_order"), value("min_pad"), calls.length]).toEqual(["482", "distance", "large", 1]);
		expect(text(status)).toStartWith("Searched only 482 of 10,000 ly.");
		expect(text(status)).toContain("These results are for the previous search.");
		await click(`${recovery} button`, "Order by nearest first");
		expect(value("sell_order")).toBe("price");
		await click(`${recovery} button`, "Order by nearest first");
		await click(`${status} button`, "Search again");
		await waitFor(() => calls.length === 2 && text(status).startsWith("1 market found. Nearest first."));
		const [first, second] = calls.map(call => call.body!);
		expect(second).toEqual({ ...first, radius_ly: 482, filter: { ...first.filter as object, order: "distance" } });
		expect(second.center).toEqual([1, 2, 3]);
		expect(all(recovery)).toHaveLength(0);
		expect(document.activeElement).toBe(get(".search-found"));
	});
	for (const [url, field] of [["mode=exploration&kind=value&sort=value", "sort"], ["mode=farming", "farming_order"]]) {
		await page(`/search?${url}`, () => Response.json(stopped(0)), async ({ calls, click, value, waitFor, all }) => {
			await waitFor(() => all(recovery).length);
			await click(`${recovery} button`, "Order by nearest first");
			expect([value(field), calls.length]).toEqual(["distance", 1]);
		});
	}
});

test("a repeat keeps the coverage of the earlier results while it runs and when it fails", async () => {
	for (const [error, title] of [["galaxy_query_busy", "Search is busy."], ["galaxy_query_timeout", "The search timed out."]]) {
		let answer = () => Promise.resolve(Response.json(stopped(482, [marketRow("Rich")])));
		await page("/search?commodity=Gold&radius_ly=10000", () => answer(), async ({ all, submit, text, waitFor }) => {
			await waitFor(() => all("tbody tr").length === 1);
			let fail = () => {};
			const held = new Promise<void>(done => { fail = done; });
			answer = () => held.then(() => Response.json({ error }, { status: 503 }));
			await submit();
			const kept = "These are the results from just now.";
			await waitFor(() => text(status).startsWith(`Searching…${kept}Searched only 482 of 10,000 ly.`));
			fail();
			await waitFor(() => text(status).startsWith(title));
			expect(text(status)).toContain(kept);
			expect(text(status)).toContain("Searched only 482 of 10,000 ly.");
			expect(all("tbody tr")).toHaveLength(1);
		});
	}
});

const going = ".search-continue";
const token = "synthetic-continuation";
/** An answer that can go on. */
const partial = (radius: number, rows: object[], next = token) => ({ ...stopped(radius, rows), continuation: { token: next, expires_in_seconds: 600, requests_left: 14 } });
const continuePath = "/v1/dashboard/search/galaxy/continue";
const near = marketRow("Near", { id: "1", distance_ly: 5, sell_price: 100 });
const far = marketRow("Far", { id: "2", distance_ly: 900, sell_price: 900 });
const sale = "/search?commodity=Gold&side=sell&radius_ly=1000";

test("a search goes on part by part and keeps what it found until the longer answer is there", async () => {
	const waits: ((response: Response) => void)[] = [];
	await page(sale, call => call.path === continuePath ? new Promise<Response>(done => { waits.push(done); }) : Response.json(partial(100, [near])), async fixture => {
		const { all, calls, click, get, text, waitFor } = fixture;
		await waitFor(() => all(going).length === 1);
		expect(calls.map(({ path, query }) => [path, query.get("resumable")])).toEqual([[commodityPath, "true"]]);
		// The button comes with the results and stays out of what is read out.
		expect(names(fixture)).toEqual(["Near Port"]);
		expect(all(`${status} button`)).toHaveLength(0);
		await click("thead button", "Distance");
		const button = get(`${going} button`);
		button.focus();
		await click(`${going} button`, "Continue searching");
		expect(text(status)).toContain("Searching farther out than 100 ly…");
		expect(text(status)).toContain("Searched only 100 of 1,000 ly.");
		expect(names(fixture)).toEqual(["Near Port"]);
		expect(text(going)).toBe("Stop");
		await act(async () => waits[0](Response.json(partial(400, [near], "second"))));
		await waitFor(() => text(status).startsWith("Searched only 400 of 1,000 ly."));
		expect(document.activeElement).toBe(button);
		await click(`${going} button`, "Continue searching");
		await act(async () => waits[1](Response.json({ rows: [far, near], search_complete: true, searched_radius_ly: 1000, center_context: confirmed })));
		await waitFor(() => text(status).startsWith("2 markets found. Highest price first."));
		expect(calls.slice(1).map(({ path, body }) => [path, body])).toEqual([[continuePath, { token }], [continuePath, { token: "second" }]]);
		expect(all(going)).toHaveLength(0);
		expect(document.activeElement).toBe(get(".search-found"));
		// The order that was chosen is still there.
		expect(names(fixture)).toEqual(["Near Port", "Far Port"]);
	});
});

test("two clicks send one request, and a stopped one leaves the results and can go on", async () => {
	const signals: AbortSignal[] = [];
	await page(sale, call => call.path === continuePath ? new Promise<Response>(() => {}) : Response.json(partial(100, [near])), async fixture => {
		const { all, calls, click, get, submit, text, waitFor } = fixture;
		const { fetch } = globalThis;
		globalThis.fetch = ((target: string, init: RequestInit) => {
			if (target.startsWith(continuePath)) signals.push(init.signal!);
			return fetch(target, init);
		}) as typeof globalThis.fetch;
		await waitFor(() => all(going).length === 1);
		await act(async () => { const button = get(`${going} button`); button.click(); button.click(); });
		expect(signals).toHaveLength(1);
		await waitFor(() => text(going) === "Stop");
		await click(`${going} button`, "Stop");
		expect(signals[0].aborted).toBe(true);
		expect(text(status)).toContain("Stopped. The results within 100 ly are still here.");
		expect(names(fixture)).toEqual(["Near Port"]);
		await click(`${going} button`, "Continue searching");
		expect(signals.map(({ aborted }) => aborted)).toEqual([true, false]);
		// A new search calls it off.
		await submit();
		await waitFor(() => calls.length === 4 && text(going) === "Continue searching");
		expect(signals.map(({ aborted }) => aborted)).toEqual([true, true]);
		expect(text(status)).not.toMatch(/farther out than|Stopped/);
	});
});

test("a search that can't go on says why, keeps its results and offers what helps", async () => {
	for (const [code, error, message, button] of [
		[410, "search_continuation_gone", "This search can no longer go on. Too much time has passed", "Start this search again"],
		[409, "search_continuation_stale", "The database changed.", "Start this search again"],
		[409, "search_continuation_other_commander", "This search belongs to another commander.", "Start this search again"],
		[409, "search_continuation_work_limit", "This search has had all the time it may take.", "Start this search again"],
		[409, "search_continuation_running", "This search is still running.", "Continue searching"],
		[429, "read_busy", "Search is busy.", "Continue searching"],
		[503, "galaxy_query_timeout", "The search timed out.", "Continue searching"],
	] as const) {
		await page(sale, call => call.path === continuePath ? Response.json({ error }, { status: code }) : Response.json(partial(100, [near])), async fixture => {
			const { all, calls, click, text, waitFor } = fixture;
			await waitFor(() => all(going).length === 1);
			await click(`${going} button`);
			await waitFor(() => text(status).includes(message));
			expect(text(status)).toContain("The results within 100 ly are still here.");
			expect(names(fixture)).toEqual(["Near Port"]);
			expect(text(going)).toBe(button);
			await click(`${going} button`);
			await waitFor(() => calls.length === 3);
			expect(calls[2].path).toBe(button === "Continue searching" ? continuePath : commodityPath);
		});
	}
	for (const [unavailable, reason] of [["relative_time", "depends on the time of the search"], ["data_changed", "The database changed"], ["later_reason", "can't go on from here. Try again"]]) {
		await page(sale, () => Response.json({ ...stopped(100, [near]), continuation: { unavailable } }), async ({ all, text, waitFor }) => {
			await waitFor(() => all(recovery).length === 2);
			expect(text(recovery)).toContain(reason);
			expect(all(going)).toHaveLength(0);
		});
	}
	// Nothing was covered, or the server does not know of any of this.
	for (const answer of [{ ...stopped(0), continuation: { unavailable: "no_progress" } }, stopped(100, [near])]) {
		await page(sale, () => Response.json(answer), async ({ all, waitFor }) => {
			await waitFor(() => all(recovery).length === 1);
			expect(all(going)).toHaveLength(0);
		});
	}
});

test("a failed repeat of a search without coverage offers one way to try again", async () => {
	let fail = false;
	await page("/search?commodity=Gold", () => fail ? new Response(null, { status: 502 }) : Response.json(stopped(0)), async ({ all, click, text, waitFor }) => {
		await waitFor(() => all(recovery).length);
		fail = true;
		await click(`${recovery} button`, "Try the same search again");
		await waitFor(() => text(status).startsWith("Search is unavailable."));
		expect(text(status)).toContain("Coverage was not established.");
		expect(all("button").filter(({ textContent }) => /^Try .*again$/.test(textContent!)).map(({ textContent }) => textContent)).toEqual(["Try again"]);
	});
});

test("gaps in the catalog keep known bodies apart from missing ones and never claim an unvisited system", async () => {
	let made = 0;
	const row = (name: string, body_count: number | null, updated_at: string | null, catalog: object) => ({
		address: String(++made), name, position_ly: [1, 2, 3], distance_ly: 3.74, body_count, population: null, updated_at,
		catalog: {
			reported_total: body_count, cataloged: 0, stars: 0, planets: 0, gap: null, no_record_at_least: null, lacking_detail: 0, unknown_kind: 0,
			route_only: false, newest_scan_at: null, oldest_scan_at: null, unmapped: 0, footfalls: 0, oldest_claim_at: null, ...catalog,
		},
	});
	const answers = [
		{ search_complete: false, searched_radius_ly: 41.26, rows: [
			row("Thirty-seven", 37, days(400), { state: "missing_bodies", cataloged: 6, stars: 1, planets: 5, gap: 31, no_record_at_least: 31, lacking_detail: 2, newest_scan_at: days(9), oldest_scan_at: days(400), unmapped: 2, footfalls: 1, oldest_claim_at: days(8) }),
			row("Lone star", 3, days(1), { state: "missing_bodies", cataloged: 1, stars: 1, gap: 2, no_record_at_least: 1, unknown_kind: 1 }),
			row("No total", null, days(2), { state: "no_total", cataloged: 1, stars: 1 }),
			row("Plotted", null, null, { state: "undated", route_only: true }),
			row("Carrier", null, null, { state: "undated" }),
		] },
		{ search_complete: true, searched_radius_ly: 100, rows: [
			row("Zero", 0, days(1), { state: "zero_total" }),
			row("Too many", 1, days(1), { state: "inconsistent", cataloged: 2, stars: 1, planets: 1 }),
			row("Counted", 1, days(1), { state: "count_matches", cataloged: 1, stars: 1 }),
		] },
		{ search_complete: false, searched_radius_ly: 12, rows: [] },
	];
	let asked = 0;
	await page("/search?mode=systems&catalog=missing_bodies,no_total,undated", () => Response.json({ center_context: confirmed, ...answers[asked++] }), async page => {
		const { all, calls, click, submit, text, waitFor } = page;
		const card = (at: number) => all(".search-card")[at].textContent!;
		await waitFor(() => all(".search-card").length === 5);
		expect(calls[0].body).toEqual({ limit: 20, filter: { catalog: ["missing_bodies", "no_total", "undated"] } });
		expect(text(status)).toContain("Searched only 41.2 of 100 ly.");
		for (const words of ["A honk supplies the body total", "FSS scans identify the bodies", "Mapping is a separate opportunity", "your own scans are on the Commander page"]) expect(text(status)).toContain(words);
		expect(text("main")).not.toMatch(/unvisited|never visited|undiscovered/i);
		expect(facts(page)).toMatchObject({
			"Catalog": "Bodies missingFSS scans identify bodies", "Bodies not cataloged": "31", "Reported total": "37",
			"Stars and planets known": "6 (1 star, 5 planets and moons)", "Known without details": "2", "Bodies of unknown type": "0", "Minimum bodies without a record": "31",
			"Newest scan": "9 days ago", "System last seen": "1 year ago", "Unmapped": "2", "First-footfall leads": "1", "Oldest claim report": "8 days ago",
		});
		expect(facts(page, 1)).toMatchObject({ "Bodies not cataloged": "2", "Stars and planets known": "1 (1 star, 0 planets and moons)", "Bodies of unknown type": "1", "Minimum bodies without a record": "1" });
		expect(facts(page, 2).Catalog).toBe("No body totalA honk gives the total");
		expect(card(2)).toMatch(/Unknown: .*reported total/);
		expect(facts(page, 3).Catalog).toBe("Known only from routesA honk gives a date and a total");
		expect(facts(page, 4).Catalog).toBe("No dated visitA honk gives a date and a total");
		expect(card(4)).toMatch(/Unknown: .*system last seen/);

		for (const label of ["Fewer bodies", "No body total", "No dated visit", "reported as zero", "More bodies known", "Total matches"]) await click(".search-options label", label);
		await submit();
		await waitFor(() => calls.length === 2 && all(".search-card").length === 3);
		expect(calls[1].body).toEqual({ limit: 20, filter: { catalog: ["zero_total", "inconsistent", "count_matches"] } });
		expect<(string | undefined)[][]>([0, 1, 2].map(at => [facts(page, at).Catalog, facts(page, at)["Reported total"], facts(page, at)["Bodies not cataloged"]])).toEqual([
			["Reported as zeroA honk can correct the total", "0", undefined],
			["More known than reportedA honk can correct the total", "1", undefined],
			["Total matchesCheck for missing scan details", "1", undefined],
		]);

		// Time that ran out is not an answer about the systems that were not reached.
		await click(".search-options label", "reported as zero");
		await submit();
		await waitFor(() => calls.length === 3 && text(status).startsWith("Searched only 12 of 100 ly."));
		expect(text(status)).toContain("No matches within 12 ly.");
	});
});

test("service choices change only the services, wait for a submit and mark the earlier results", async () => {
	const place = { address, name: "Far Reach", position_ly: [1, 2, 3], updated_at: null };
	await page(`/search?mode=stations&services=Shipyard&radius_ly=25&min_pad=large&max_arrival_ls=1000&include_carriers=true&system=${address}`, call =>
		call.path === `/v1/galaxy/system/${address}` ? Response.json(place) : Response.json({ search_complete: true, rows: [stationRow("Near")] }),
	async ({ all, calls, click, router, submit, text, value, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 1);
		const first = calls[0].body as { filter: object };
		expect(first).toMatchObject({ center: place.position_ly, radius_ly: 25, filter: { services: ["Shipyard"], min_pad: "large", max_arrival_ls: 1000 } });
		const pressed = () => all('.search-form button[aria-pressed="true"]').map(button => button.textContent);
		expect(pressed()).toEqual([]);
		for (const [label, services] of [
			["Repair and refuel", ["Refuel", "Repair"]],
			["Sell exploration data", ["Universal Cartographics"]],
			["Sell biological samples", ["Vista Genomics"]],
			["Trade materials", ["Material Trader"]],
			["Find Interstellar Factors", ["Interstellar Factors"]],
		] as const) {
			const [before, href] = [calls.length, router.history.location.href];
			await click(".search-form button", label);
			expect([calls.length, router.history.location.href]).toEqual([before, href]);
			expect([all(`${status} .search-outdated`).length, all("tbody tr").length]).toEqual([1, 1]);
			expect(pressed()).toEqual([label]);
			expect(value("min_pad")).toBe("large");
			expect(text(".search-center")).toContain("Far Reach");
			await submit();
			await waitFor(() => calls.length === before + 1 && all("tbody tr").length === 1);
			expect(calls[before].body as object).toEqual({ ...first, filter: { ...first.filter, services: [...services] } });
			expect(all(".search-outdated")).toHaveLength(0);
			expect(pressed()).toEqual([label]);
			expect(router.history.location.href).toContain(`system=${address}`);
		}
	});
});

test("presets for systems find influence and possible acquisitions", async () => {
	const power = "edmund_mahon";
	const row = {
		address, name: "Target", distance_ly: 45, position_ly: [45, 0, 0],
		support: { name: "Anchor", distance_ly: 18, power_state: "fortified" },
		powers: [power], power_state: "unoccupied", controlling_faction: "Local faction",
		factions: [{ name: "Local faction", influence_percent: 55 }, { name: "Velloran Cooperative", influence_percent: 22.1, pending_states: ["expansion"] }],
	};
	await page("/search?mode=systems", () => Response.json({ center_context: confirmed, search_complete: true, rows: [row] }),
		async ({ click, submit, calls, text, waitFor, set }) => {
			await set("radius_ly", "125");
			for (const [label, field, name, filter, reported] of [
				["Influence of my faction", "faction", "Velloran Cooperative", { min_population: 1, faction: "Velloran Cooperative" }, "Expansion"],
				["Systems my power can acquire", "acquisition_power", "Edmund Mahon", { min_population: 1, power_states: ["unoccupied"], acquisition_power: power }, "Unoccupied"],
			] as const) {
				const before = calls.length;
				await click("button", label);
				expect(calls).toHaveLength(before);
				// Nobody is on a list, so the preset asks.
				expect(document.activeElement?.getAttribute("name")).toBe(field);
				expect(document.querySelector(".search-form [role=alert]")).toBeNull();
				await set(field, name);
				await submit();
				await waitFor(() => calls.length > before && text(".search-results").includes(reported));
				expect(calls[before].body).toEqual({ filter, radius_ly: 125, limit: 100 });
				if ("faction" in filter) expect(text(".search-results")).toContain("22.1");
			}
		});
});

const score = (score: number, ...reasons: object[]) => ({ score, reasons });
const people = { address: "77", name: "Source", distance_ly: 9.5, population: 2_000_000, economy: "refinery", second_economy: "none", power: "yuri_grom", power_state: "stronghold" };
const colonyRow = (name: string, supplies: number, fields: object = {}) => ({
	address, name, distance_ly: 20, home_distance_ly: 20, position_ly: [1, 2, 3], star_class: "K", body_count: 9, updated_at: days(3), total: supplies / 2,
	scores: {
		supplies: score(supplies, { fact: "near_landable_rocky", count: 1, points: 10 }, { fact: "landable_rocky", count: 2, points: 50 }),
		room: score(0), special: score(0), location: score(32, { fact: "home", distance_ly: 20, points: 32 }),
	},
	scan: { state: "partial", reported_total: 9, known: 7, scanned: 6 },
	bodies: { stars: 1, planets: 6, landable: 4, kinds: [{ class: "rocky", count: 2, landable: 2 }] },
	refinery_world: { body_id: 3, name: `${name} 3`, arrival_ls: 640 }, rings: [], port_economies: [{ economy: "refinery", bodies: 2 }],
	inhabited_within_15_ly: 1, nearest_inhabited: people, supply_hub: people, power_support: people,
	claim_station: { id: market, name: "Claim Port", faction: "Velloran Cooperative", allegiance: "empire", arrival_ls: 789, docked_at: days(6), largest_pad: "large", distance_ly: 9.5, system: people }, warnings: [],
	...fields,
});
const colonyPath = "/v1/dashboard/search/galaxy/colonies";

test("a colony search asks for what matters, and its cards say why, what is unknown and what to check", async () => {
	const unscanned = {
		scores: { supplies: score(0), room: score(0), special: score(0), location: score(32, { fact: "home", distance_ly: 20, points: 32 }) },
		scan: { state: "none", reported_total: null, known: 0, scanned: 0 }, bodies: { stars: 0, planets: 0, landable: 0, kinds: [] }, refinery_world: null, port_economies: [], claim_station: null,
		warnings: [{ kind: "colonization_beacon", name: null, seen_at: days(40) }, { kind: "unknown_population", name: null, seen_at: null }],
	};
	const short = { name: null, scan: undefined, bodies: undefined, rings: undefined, port_economies: undefined, claim_station: null, details_missing: true, address: "43" };
	const rows = [colonyRow("Rocky", 74), colonyRow("Empty", 60, { address: "42", total: 8, ...unscanned }), colonyRow("", 10, { ...short, total: 7 })];
	await page("/search", () => Response.json({ center_context: confirmed, search_complete: true, rows }), async fixture => {
		const { all, calls, click, get, set, submit, text, value, waitFor } = fixture;
		await click(".search-modes a", "Colonization");
		await waitFor(() => calls.length === 1);
		expect(calls[0]).toMatchObject({ path: colonyPath, body: { radius_ly: 100, limit: 20, filter: { weights: { supplies: 5, room: 5, special: 5, location: 5 } } } });
		expect(all(".search-form [type=range]").map(slider => slider.getAttribute("name"))).toEqual(["supplies", "room", "special", "location"]);
		expect(text(".search-form")).toContain("It can’t see claims, permits, free building sites or what a port will produce");

		await click("button", "Self-sufficient");
		expect([value("supplies"), value("room"), value("special"), value("location")]).toEqual(["10", "5", "1", "3"]);
		await click(".search-options label input", undefined);
		await set("departure_power", "yuri_grom");
		await set("claim_faction", "Velloran Cooperative");
		expect(calls).toHaveLength(1);
		await submit();
		await waitFor(() => calls.length === 2 && all(".search-card").length === 3);
		expect(calls[1].body).toEqual({ radius_ly: 100, limit: 20, filter: {
			weights: { supplies: 10, room: 5, special: 1, location: 3 }, must_have: ["landable_rocky"], claim_faction: "Velloran Cooperative", departure_power: "yuri_grom",
		} });

		expect(names(fixture)).toEqual(["Rocky", "Empty", "Unnamed system"]);
		const [rocky, empty, unread] = all(".search-card").map(card => card.textContent!.replace(/\s+/g, " "));
		expect(rocky).toContain("37 of 100");
		// The reason with the most points comes first.
		expect(rocky).toContain("Own supplies742 landable rocky worlds1 rocky world within 2,000 ls");
		for (const said of ["6 of 9 bodies scanned", "20 ly from the start", "Claim Port in Source", "Owned by Velloran Cooperative. Contact seen 6 days ago.", "Ports would lean toRefinery", "Rocky 3, 640 ls from the star, has a site for a Civilian surface port", "Yuri Grom", "2 landable rocky worlds +50", "(74 × 10 + 0 × 5 + 0 × 1 + 32 × 3) ÷ 19 = 37", "Special worlds0Nothing known that counts."]) expect(rocky).toContain(said);
		// Nobody looked, which is not the same as nothing.
		for (const said of ["Not scanned", "Own suppliesUnknownNobody scanned it.", "No contact known", "A colonization beacon was reported here. It belongs to a claim, which may have ended since. Reported 1 month ago.", "Nobody reported whether people live here."]) expect(empty).toContain(said);
		expect(empty).not.toContain("landable world");
		// It was not read, which is not the same as none.
		expect(unread).toContain("ran out of time");
		expect(unread).not.toContain("No contact known");
		expect(get<HTMLAnchorElement>('.search-card a[href^="/explorer"]').getAttribute("href")).toContain(`system=${address}`);

		await set("location", "0");
		expect(text(".search-status")).toContain("The form has changed");
	});
});

test("colony results can be sorted by each score", async () => {
	const rows = [colonyRow("First", 40, { total: 90 }), colonyRow("Second", 80, { total: 50, address: "42", distance_ly: 3 })];
	await page("/search?mode=colonies", () => Response.json({ center_context: confirmed, search_complete: true, rows }), async fixture => {
		await fixture.waitFor(() => names(fixture).length === 2);
		expect(names(fixture)).toEqual(["First", "Second"]);
		await fixture.type(".search-results select", "supplies");
		expect(names(fixture)).toEqual(["Second", "First"]);
		await fixture.type(".search-results select", "distance");
		expect(names(fixture)).toEqual(["Second", "First"]);
	});
});

test("an old link to a search for colonies among systems opens Colonization and says what is left out", async () => {
	await page(`/search?mode=systems&survey=footfall&min_leads=3&colonizable=true&max_population=0&rocky=true&metal=true&claim_faction=Velloran+Cooperative&departure_power=Arissa+Lavigny-Duval&radius_ly=75&limit=100&system=${address}`,
		({ path }) => path.startsWith("/v1/galaxy/system") ? Response.json({ address, name: "Far Reach", position_ly: [1, 2, 3], updated_at: null }) : Response.json({ center_context: confirmed, search_complete: true, rows: [colonyRow("Rocky", 74)] }),
		async ({ all, calls, get, submit, text, value, waitFor }) => {
			expect(get(".search-modes [aria-current=page]").textContent).toBe("Colonization");
			expect([value("claim_faction"), value("departure_power"), value("radius_ly")]).toEqual(["Velloran Cooperative", "arissa_lavigny_duval", "75"]);
			await waitFor(() => calls.some(({ path }) => path === colonyPath) && all(".search-card").length === 1);
			expect(calls.find(({ path }) => path === colonyPath)!.body).toMatchObject({ radius_ly: 75, limit: 100, filter: {
				must_have: ["landable_rocky"], claim_faction: "Velloran Cooperative", departure_power: "arissa_lavigny_duval",
			} });
			expect(text(status)).toContain("Left out: Exploration: First-footfall pockets; Minimum leads per system: 3; Require a high metal content world.");
			await submit();
			expect(calls.at(-1)!.body).toMatchObject({ filter: { must_have: ["landable_rocky"] } });
		});
});

test("an old link that names a claim station stays a search for systems", async () => {
	const claim = { id: "35", name: "Claim Port", faction: "Velloran Cooperative", largest_pad: "large", arrival_ls: 789, docked_at: null };
	const row = { address, name: "Target", distance_ly: 2, position_ly: [1, 2, 3], departure: { name: "Source", address: "77", distance_ly: 9, claim_station: claim } };
	await page("/search?mode=systems&claim_faction=Velloran+Cooperative&survey=overview&metal=true&radius_ly=75", () => Response.json({ center_context: confirmed, search_complete: true, rows: [row] }),
		async ({ all, calls, get, set, text, waitFor }) => {
			expect(get(".search-modes [aria-current=page]").textContent).toBe("Systems");
			await waitFor(() => all(".search-results").length === 1);
			expect(calls[0]).toMatchObject({ path: systemPath, body: { radius_ly: 75, filter: { survey: "overview", claim_faction: "Velloran Cooperative", bodies: [{ like: { classes: ["high_metal_content"] } }] } } });
			expect(text(".search-results")).toContain("Claim Port");
			// Without a value it is gone, as for everybody else.
			await set("claim_faction", "");
			expect(all('[name="claim_faction"], [name="departure_faction"], [name="colonizable"]')).toHaveLength(0);
		});
});

test("a colony search with a home system says so, even at the same distance", async () => {
	await page("/search?mode=colonies&home_system=Aster", () => Response.json({ center_context: confirmed, search_complete: true, rows: [colonyRow("Rocky", 74)] }), async ({ all, text, waitFor }) => {
		await waitFor(() => all(".search-card").length === 1);
		expect(text(".search-card")).toContain("20 ly from home");
		expect(text(".search-card")).not.toContain("from the start");
	});
});

test("a score that ends at 100 shows the sum of its points", async () => {
	const special = score(100, { fact: "earth_like", count: 3, points: 60 }, { fact: "black_holes", count: 1, points: 25 }, { fact: "water_worlds", count: 2, points: 25 });
	const row = colonyRow("Eden", 74);
	await page("/search?mode=colonies", () => Response.json({ center_context: confirmed, search_complete: true, rows: [{ ...row, scores: { ...row.scores, special } }] }), async ({ all, text, waitFor }) => {
		await waitFor(() => all(".search-card").length === 1);
		expect(text(".search-card").replace(/\s+/g, " ")).toContain("Score 110, counts as 100");
	});
});

test("exploration shows what each kind ranks by and never claims an unvisited body", async () => {
	const bodyRow = (fields: object) => ({
		system: { address, name: "Aster", position_ly: [1, 2, 3] }, body_id: 3, name: "Aster 3", distance_ly: 3.74, class: "rocky_body",
		landable: true, arrival_ls: 500, scanned_at: days(1), signals_at: days(5), genera_at: days(3), claims: { observed_at: days(2) }, ...fields,
	});
	const results = [
		[bodyRow({}), bodyRow({ body_id: 4, name: null })],
		[bodyRow({ value_cr: 1_200_000, terraforming: "terraformable", landable: null })],
		[
			bodyRow({ signals: [{ name: "biological", count: 2 }, { name: "stratum", count: null }, { name: "brain_trees", count: null }], gravity_g: 0.123, atmosphere: "thin_ammonia" }),
			bodyRow({ body_id: 5, signals: [{ name: "biological", count: 1 }], genera_at: null, gravity_g: null, atmosphere: null }),
		],
	];
	let asked = 0;
	await page("/search?mode=exploration&radius_ly=50", () => Response.json({ center_context: confirmed, search_complete: true, rows: results[asked++] }), async page => {
		const { all, calls, set, submit, text, waitFor } = page;
		const cells = () => all("tbody tr").map(row => [...row.children].map(cell => cell.textContent));
		await waitFor(() => all("tbody tr").length === 2);
		expect(text(status)).toContain("2 bodies found. Nearest first.A public scan reported no footfall at the time shown; someone may have landed since.");
		expect(text("main")).not.toMatch(/unvisited|never visited|undiscovered/i);
		expect(names(page)).toEqual(["Aster 3", "Unnamed body"]);
		expect(cells()[0].at(-1)).toBe("2 days ago");
		expect(all('[name="min_value"], [name="genus"], [name="landable_only"]')).toHaveLength(0);

		await set("kind", "value");
		await set("sort", "value");
		await submit();
		await waitFor(() => calls.length === 2 && all("tbody tr").length === 1);
		expect(calls[1].body).toEqual({ filter: { min_value_cr: 0, order: "value" }, radius_ly: 50, limit: 20 });
		expect(cells()).toEqual([["Aster 3Rocky body", "AsterOn the map", "1,200,000 Cr", "Terraformable", "Unknown", "3.7 ly", "500 ls", "1 day ago"]]);
		expect(text(status)).toContain("1 body found. Highest value first.");

		await set("kind", "biology");
		expect(all('[name="include_unconfirmed"]')).toHaveLength(0);
		await set("genus", "Stratum");
		expect(all('[name="include_unconfirmed"]')).toHaveLength(1);
		await submit();
		await waitFor(() => calls.length === 3 && all("tbody tr").length === 2);
		expect(calls[2].body).toEqual({ filter: { signals: [{ name: "Stratum" }] }, radius_ly: 50, limit: 20 });
		expect(cells().map(row => row.slice(2))).toEqual([
			["Stratum, Brain trees", "2", "0.12 g", "Thin ammonia", "Yes", "3.7 ly", "500 ls", "3 days ago"], ["Not reported yet", "1", "Unknown", "Unknown", "Yes", "3.7 ly", "500 ls", "5 days ago"],
		]);
	});
});

test("hotspots say in which ring they are, and keep an unknown number apart from none", async () => {
	// The body's own time is about its surface.
	const body = (body_id: number, signals: object[]) => ({
		system: { address, name: "Aster", position_ly: [1, 2, 3] }, body_id, name: `Aster ${body_id}`, distance_ly: 3.74, class: "gas_giant_class_one", arrival_ls: 500, signals_at: days(1), scanned_at: days(1),
		rings: [{ ordinal: 1, name: `Aster ${body_id} A Ring`, class: "metallic", signals_at: days(5) }, { ordinal: 2, signals_at: days(8) }], signals,
	});
	await page("/search?mode=exploration&kind=hotspot&mineral=painite", () => Response.json({ center_context: confirmed, search_complete: true, rows: [
		body(3, [{ name: "painite", count: 2, ring: 1 }, { name: "platinum", count: 4, ring: 1 }, { name: "painite", count: 1, ring: 2 }]), body(4, [{ name: "painite", count: null, ring: 1 }]),
	] }), async ({ all, calls, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 2);
		expect(calls[0].body).toEqual({ filter: { signals: [{ name: "painite" }] }, radius_ly: 100, limit: 20 });
		expect(all("tbody tr").map(row => [...row.children].slice(2).map(cell => cell.textContent))).toEqual([
			["2 in A RingMetallic1 in B Ring", "3.7 ly", "500 ls", "8 days ago"], ["Unknown number in A RingMetallic", "3.7 ly", "500 ls", "5 days ago"],
		]);
		expect(text(status)).toContain("It does not say how much there is to mine.");
	});
});

test("a range that can match nothing is explained and not sent", async () => {
	await page("/search?mode=systems&min_bodies=9&max_bodies=3", () => Response.json({ rows: [] }), async ({ calls, set, submit, text, waitFor }) => {
		expect(text(".search-problem")).toBe("Enter at least the minimum number of bodies.");
		await submit();
		expect(calls).toHaveLength(0);
		await set("max_bodies", "9");
		await submit();
		await waitFor(() => calls.length === 1);
		expect(calls[0].body).toMatchObject({ filter: { min_bodies: 9, max_bodies: 9 } });
	});
});

test("explorer links aim the camera at the system only when all coordinates are known", async () => {
	const row = (coords?: Row["coords"]): Row => ({ system_address: address, coords });
	expect(explorerSearch(row([-9530.53125, -0.04, 64.28]))).toEqual({ system: address, t: "-9530.5,0,64.3", d: 60 });
	for (const coords of [undefined, [1, null, 3], [1, 2]]) expect(explorerSearch(row(coords))).toEqual({ system: address });
	await page("/search?mode=commodities&commodity=Gold", () => Response.json({
		rows: [marketRow("Near", { system: { address, name: null, position_ly: [1.25, -2, 3] } })],
	}), async ({ all, get, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 1);
		const href = get('tbody a[href^="/explorer"]').getAttribute("href")!;
		const params = new URL(href, "http://fixture.test").searchParams;
		expect(Object.fromEntries(params)).toEqual({ system: address, t: "1.3,-2,3", d: "60" });
	});
});

test("an observation dated in the future has an unknown age and sorts last", () => {
	const now = Date.parse("2026-01-02T00:00:00Z");
	expect(ageText("2198-09-24T02:41:44.000000000Z", now)).toBeUndefined();
	expect(ageText("2026-01-02T00:01:00Z", now)).toBe("just now");
	expect(ageText("2026-01-01T00:00:00Z", now)).toBe("1 day ago");
	const observed = commodities.columns({}).find(column => column.id === "observed")!;
	const row = (system_address: string, observed: string): Row => ({ system_address, observed });
	const rows = [row("1", "2198-09-24T02:41:44Z"), row("2", days(3)), row("3", days(1))];
	expect(sortRows(rows, observed, false).map(item => item.system_address)).toEqual(["3", "2", "1"]);
	expect(sortRows(rows, observed, true).map(item => item.system_address)).toEqual(["2", "3", "1"]);
});

test("submitting an earlier search again asks the API again", async () => {
	await page("/search", () => Response.json({ results: [], center_context: confirmed }), async ({ calls, router, set, submit, text, waitFor }) => {
		for (const [index, commodity] of ["Gold", "Silver", "Gold"].entries()) {
			await set("commodity", commodity);
			await submit();
			await waitFor(() => calls.length === index + 1 && text(status).startsWith("No matches."));
		}
		expect(calls.map(call => (call.body!.filter as { commodity: string }).commodity)).toEqual(["Gold", "Silver", "Gold"]);
		await act(async () => router.history.back());
		await waitFor(() => text(status).startsWith("No matches."));
		expect(calls).toHaveLength(3);
	});
});

test("commodity edits mark the earlier prices until submission or history navigation", async () => {
	await page("/search?mode=commodities&commodity=Gold", call => Response.json({
		search_complete: true, rows: [marketRow((call.body!.filter as { commodity: string }).commodity)],
	}), async ({ router, calls, all, text, set, submit, waitFor }) => {
		const marked = () => all(".search-outdated").length > 0;
		await waitFor(() => all("tbody tr").length === 1);
		await set("commodity", "Silver");
		expect(text("tbody")).toContain("Gold Port");
		expect([marked(), calls.length]).toEqual([true, 1]);
		await submit();
		await waitFor(() => text("tbody").includes("Silver Port"));
		expect(marked()).toBe(false);
		await set("commodity", "Iron");
		expect(marked()).toBe(true);
		await act(async () => router.history.back());
		await waitFor(() => text("tbody").includes("Gold Port"));
		expect(marked()).toBe(false);
		await act(async () => router.history.forward());
		await waitFor(() => text("tbody").includes("Silver Port"));
		expect(marked()).toBe(false);
	});
});

test("results are marked as outdated while the form asks for something else", async () => {
	await page(`/search?mode=stations&services=Refuel%2CRepair&radius_ly=25&system=${address}`, call => {
		if (call.path === `/v1/galaxy/system/${address}`) return Response.json({ address, name: "Far Reach", position_ly: [1, 2, 3], updated_at: null });
		return Response.json({ search_complete: true, rows: [stationRow("Near")] });
	}, async ({ all, calls, click, get, set, submit, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 1);
		const marked = () => all(`${status} .search-outdated`).length === 1;
		expect(marked()).toBe(false);
		await set("radius_ly", "50");
		expect([marked(), all("tbody tr").length, calls.length]).toEqual([true, 1, 1]);
		expect(text(status)).toContain("These results are for the previous search.");
		// The same value written another way asks for the same thing.
		await set("radius_ly", " 25 ");
		expect(marked()).toBe(false);
		// A value that cannot be used differs too.
		await set("radius_ly", "far");
		expect(marked()).toBe(true);
		await set("radius_ly", "25");
		// Choices count whatever the order they were made in.
		await click(".search-options label", "Refuel");
		expect(marked()).toBe(true);
		await click(".search-options label", "Refuel");
		expect(marked()).toBe(false);
		await click(".search-center button", "Use my position");
		expect([marked(), all("tbody tr").length]).toEqual([true, 1]);
		await submit();
		await waitFor(() => calls.length === 2 && all("tbody tr").length === 1);
		expect(calls[1].body!.center).toBeUndefined();
		expect(marked()).toBe(false);
		expect(get<HTMLInputElement>('[name="radius_ly"]').value).toBe("25");
	});
	// A preset fills the form without searching, and an empty answer is outdated too.
	await page("/search?mode=systems&q=Nowhere", () => Response.json({ search_complete: true, rows: [] }), async ({ all, calls, click, text, waitFor }) => {
		await waitFor(() => text(status).startsWith("No matches."));
		await click(".search-form button", "Influence of my faction");
		expect([all(".search-outdated").length, calls.length]).toEqual([1, 1]);
	});
});

test("a failed refresh of the center keeps the results", async () => {
	let lookups = 0;
	await page("/search?commodity=Gold&system=42", call => {
		if (call.path !== "/v1/galaxy/system/42") return Response.json({ rows: [marketRow("Near")], center_context: { kind: "explicit_coordinates" } });
		return lookups++ ? new Response(null, { status: 503 }) : Response.json({ address: "42", name: "Aster", position_ly: [1, 2, 3], updated_at: null });
	}, async ({ all, client, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 1);
		await act(async () => { await client.refetchQueries({ predicate: query => query.queryKey[0] !== "search" }); });
		expect(lookups).toBeGreaterThan(1);
		expect(all("tbody tr")).toHaveLength(1);
		expect(text(status)).toContain("Centered on Aster.");
	});
});

test("a center that is unknown or only typed is explained instead of replaced", async () => {
	await page("/search?commodity=Gold&system=42", () => Response.json({ error: "system_not_found" }, { status: 404 }), async ({ all, calls, text, waitFor }) => {
		await waitFor(() => text(status).startsWith("Eddington has no record of that center system."));
		expect(all(`${status} button`)).toHaveLength(0);
		expect(calls).toHaveLength(0);
	});
	await page("/search", () => Response.json([]), async ({ calls, get, set, submit, text, type, waitFor }) => {
		const box = '.search-center [role="combobox"]';
		await set("commodity", "Gold");
		await type(box, "Sol");
		await submit();
		expect(text(".search-center .search-problem")).toBe("Choose a system from the list, or clear the box.");
		expect(document.activeElement).toBe(get(box));
		expect(calls).toHaveLength(0);
		await type(box, "");
		await submit();
		await waitFor(() => calls.length === 1);
	});
});

test("material farming keeps documented farms apart from ranked catalog candidates", async () => {
	expect(farming.request(readDraft(farming, emptyDraft(farming)).values)).toEqual({ path: materialsPath, body: {
		radius_ly: 100, limit: 20, filter: { materials: [{ name: "selenium" }], farming: true },
	} });
	expect(farming.request(readDraft(farming, { ...emptyDraft(farming), material: "selenium", radius_ly: "60", farming_order: "distance" }).values, [1, 2, 3]))
		.toEqual({ path: materialsPath, body: { radius_ly: 60, limit: 20, center: [1, 2, 3], filter: {
			materials: [{ name: "selenium" }], farming: true, farming_order: "distance",
		} } });
	const candidate = (name: string, body_id: number, distance_ly: number, farmingFacts: object) => ({
		system: { address, name: "Aster", position_ly: [1, 2, 3] }, body_id, name, distance_ly, class: "rocky_body", landable: true,
		arrival_ls: 40, gravity_g: 0.2, scanned_at: days(9), signals_at: days(9),
		farming: {
			method: { collect: "Crystalline Fragments", at: "geological sites" }, evidence: "catalog_candidate", geological_sites: "reported",
			geological_signals: 3, surface_percent: 1.5, pool_share_percent: 50,
			competing_materials: [{ name: "zinc", surface_percent: 1.5 }],
			reasons: ["3 geological signals reported.", "Historical estimate of 50.0% of the reported Crystalline Fragments pool, shared with zinc.", "1.5% of the surface, which does not set the drop rate."],
			...farmingFacts,
		},
	});
	const answer = {
		center_context: confirmed, search_complete: true, material: "selenium",
		ranking: "Bodies with reported geological signals first, then the largest share of the pool's drops.",
		method: { name: "Crystalline Fragments", found_at: "geological sites", rule: "Historical pool share.", caveats: ["Missing competitors can inflate the estimated share."],
			sources: [{ title: "A guide", url: "https://example.test/guide", published: "2018-12-20", game_version: "3.3" }] },
		rows: [
			candidate("Lean 1", 1, 9, {}),
			candidate("Rich 2", 2, 5, { surface_percent: 4, pool_share_percent: 25, competing_materials: [{ name: "zinc", surface_percent: 6 }, { name: "chromium", surface_percent: 6 }] }),
			candidate("Quiet 3", 3, 2, { method: null, geological_sites: "unknown", geological_signals: null, pool_share_percent: null, competing_materials: null }),
		],
		documented_farms: [
			{ evidence: "documented_farm", verified_by_eddington: false, system_address: "77", distance_ly: 30.5, farm: {
				material: "selenium", system: "Farm System", body: "Farm System 3 a", coordinates: [-51.48, 63.9], landmark: "Snake Wizard", headings: "280° → 255°",
				method: "Brain tree patches (3)", also_drops: [], reported_yield: "Up to 237 selenium",
				source: { title: "A logbook", url: "https://example.test/log", published: "2025-04-18", game_version: null } } },
			{ evidence: "documented_farm", verified_by_eddington: false, system_address: null, distance_ly: null, farm: {
				material: "selenium", system: "Elsewhere", body: "Elsewhere AB 1", coordinates: [71.63, -33.85], landmark: null, headings: null,
				method: "Brain tree patch", also_drops: [], reported_yield: null,
				source: { title: "Another logbook", url: "https://example.test/other", published: "2024-05-17", game_version: null } } },
		],
	};
	await page("/search?mode=farming&radius_ly=60", () => Response.json(answer), async page => {
		const { all, calls, text, waitFor } = page;
		await waitFor(() => all(".search-card").length === 3);
		expect(calls[0].body).toEqual({ radius_ly: 60, limit: 20, filter: { materials: [{ name: "selenium" }], farming: true } });
		// The API's ranking stays: less selenium with fewer competitors comes first.
		expect(names(page)).toEqual(["Lean 1", "Rich 2", "Quiet 3"]);
		expect(facts(page)).toMatchObject({
			Collect: "Crystalline Fragmentsat geological sites", "Geological sites": "Reported3 signals", "Estimated pool share": "50%", "Drops with it": "Zinc", "On the surface": "1.5%", Gravity: "0.2 g",
		});
		expect(facts(page, 1)).toMatchObject({ "Estimated pool share": "25%", "Drops with it": "Zinc, Chromium" });
		expect(facts(page, 2)).toMatchObject({ "Geological sites": "No report" });
		expect(facts(page, 2)).not.toHaveProperty("Estimated pool share");
		expect(all(".search-card > p").map(line => line.textContent)).toEqual(["Unknown: estimated pool share, collect, drops with it."]);
		expect(all(".search-card details")[0].textContent).toContain("does not set the drop rate");
		expect(text(status)).toContain("3 candidates found.");

		const farms = panel(page, "Documented farms");
		expect(farms).toContain("Farm System 3 a");
		expect(farms).toContain("Brain tree patches (3) at -51.48, 63.9, near the landmark Snake Wizard");
		expect(farms).toContain("A logbook, 2025-04-18");
		expect(farms).toContain("Eddington has not checked them");
		expect(farms).toContain("Not in Eddington’s catalog, so its distance is unknown");
		// Documented farms never appear among the catalog candidates.
		expect(all(".search-card").some(row => row.textContent!.includes("Farm System"))).toBe(false);
		const ranked = panel(page, "How these are ranked");
		expect(ranked).toContain("Missing competitors can inflate the estimated share.");
		expect(ranked).toContain("game version 3.3");
		expect(text("main")).not.toMatch(/per hour:|guaranteed (?!yield)|verified farm/i);
	});
});

// The answer is what the API gave in edd-mcp-server/tests/search_parity/farming.rs, which finds the same through MCP.
test("material farming asks for and shows what the API really answers", async () => {
	const { path, request, answer } = await Bun.file(`${import.meta.dir}/../../../edd-mcp-server/tests/fixtures/material-farming.json`).json();
	await page("/search?mode=farming", () => Response.json(answer), async page => {
		await page.waitFor(() => page.all(".search-card").length === 5);
		expect(page.calls.map(call => [call.path, call.body])).toEqual([[path, request]]);
		expect(names(page)).toEqual(["Example Lean 1", "Example Rich 1", "Example Sparse 1", "Example Unseen 1", "Example Bare 1"]);
		expect(facts(page)).toMatchObject({ Collect: "Crystalline Fragmentsat geological sites", "Estimated pool share": "50%", "Drops with it": "Zinc", "On the surface": "1.5%" });
		expect(facts(page, 1)).toMatchObject({ "Estimated pool share": "25%", "Drops with it": "Chromium, Zinc" });
		expect(facts(page, 2)).not.toHaveProperty("Estimated pool share");
		expect(facts(page, 3)).toMatchObject({ "Geological sites": "No report" });
		expect(facts(page, 4)).toMatchObject({ "Geological sites": "None reported" });
		for (const [index, { farming: { reasons } }] of answer.rows.entries()) {
			expect(page.all(".search-card details")[index].textContent).toContain(reasons.join(""));
		}
		expect(page.text("main")).toContain("Example Start");
		const farms = panel(page, "Documented farms");
		for (const { farm } of answer.documented_farms) {
			expect(farms).toContain(farm.body);
			expect(farms).toContain(farm.coordinates.join(", "));
			expect(farms).toContain(`${farm.source.title}, ${farm.source.published}`);
			expect(names(page)).not.toContain(farm.body);
		}
		const ranked = panel(page, "How these are ranked");
		expect(ranked).toContain(answer.ranking);
		expect(ranked).toContain("The historical Selenium Finder estimate");
	});
});

test("timed-out farm lookup never reports that there are no farms", async () => {
	await page("/search?mode=farming", () => Response.json({
		center_context: confirmed, search_complete: true, rows: [], documented_farms: [], farm_lookup_complete: false,
	}), async page => {
		await page.waitFor(() => panel(page, "Documented farms"));
		const farms = panel(page, "Documented farms");
		expect(farms).toContain("Farm lookup timed out");
		expect(farms).not.toContain("No documented farm");
	});
});

test("filters behind the fold are listed while they are set, and a problem opens the fold", async () => {
	await page("/search?commodity=Gold&min_pad=large&max_age_days=30", () => Response.json({ rows: [marketRow("Near")] }), async ({ all, calls, click, get, set, submit, text, value, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 1);
		const chips = () => all('[aria-label="Filters that are set"] button').map(chip => chip.textContent);
		const fold = () => get<HTMLDetailsElement>(".search-more > details");
		expect(chips()).toEqual(["Remove Smallest pad that will do: Large", "Remove Oldest report (days): 30"]);
		expect(fold().open).toBe(false);
		await click('[aria-label="Filters that are set"] button', "Smallest pad");
		expect([value("min_pad"), calls.length, all(".search-outdated").length]).toEqual(["", 1, 1]);
		await set("include_carriers", "true");
		await set("max_age_days", "soon");
		expect(fold().open).toBe(false);
		await submit();
		expect(fold().open).toBe(true);
		expect(document.activeElement).toBe(get('[name="max_age_days"]'));
		expect(text(".search-problem")).toBe("Enter a number from 0 to 36,500.");
		expect(calls).toHaveLength(1);
	});
});

test("a search that fails when it is repeated keeps the earlier results and says so", async () => {
	let fail = false;
	await page("/search?commodity=Gold", () => fail ? new Response(null, { status: 503 }) : Response.json({ rows: [marketRow("Near")] }), async ({ all, calls, submit, text, waitFor }) => {
		await waitFor(() => all("tbody tr").length === 1);
		fail = true;
		await submit();
		await waitFor(() => calls.length === 2 && text(status).startsWith("Search is unavailable."));
		expect(text(status)).toContain("These are the results from just now.");
		expect(all("tbody tr")).toHaveLength(1);
	});
});

test("a chosen sort is still there after a result was opened", async () => {
	const rows = [marketRow("Near", { distance_ly: 1 }), marketRow("Cheap", { id: "8", distance_ly: 5, buy_price: 100 })];
	await page("/search?commodity=Gold&radius_ly=77", call => call.path.endsWith("/read-station") ? new Response(null, { status: 404 }) : Response.json({ rows }), async fixture => {
		const { all, click, router, waitFor } = fixture;
		await waitFor(() => all("tbody tr").length === 2);
		await click("thead button", "Buy price");
		expect(names(fixture)).toEqual(["Cheap Port", "Near Port"]);
		await click("tbody a", "Cheap Port");
		await waitFor(() => all(".search-form").length === 0);
		expect(router.state.location.pathname).toBe("/station/8");
		await act(async () => router.history.back());
		await waitFor(() => all("tbody tr").length === 2);
		expect(names(fixture)).toEqual(["Cheap Port", "Near Port"]);
	});
});

test("the script of a page loads when somebody points at its link, and a slow one shows that it is loading", async () => {
	await page("/search", () => new Response(null, { status: 404 }), async ({ router, all, get, waitFor, click, calls }) => {
		const component = router.routesByPath["/commander"].options.component as { preload?: () => Promise<void> };
		const load = component.preload!;
		let asked = 0;
		const held = Promise.withResolvers<void>();
		component.preload = () => { asked++; return held.promise.then(load); };
		const link = all("nav a").find(({ textContent }) => textContent === "Commander")!;
		const before = calls.length;
		await act(async () => { link.dispatchEvent(new window.MouseEvent("mouseover", { bubbles: true })); });
		await waitFor(() => asked === 1);
		expect(calls).toHaveLength(before);
		expect(all(".search-form")).toHaveLength(1);

		await click("nav a", "Commander");
		expect(all("main > [role=status]")).toHaveLength(0);
		await waitFor(() => get("main > [role=status]").textContent === "Loading…");
		held.resolve();
		await waitFor(() => all("main h1, main h2").length && !all("main > [role=status]").length);
		expect(router.state.location.pathname).toBe("/commander");
	});
});

test("a page keeps its own address until the script of the next one is there", async () => {
	await page("/search?mode=systems", () => new Response(null, { status: 404 }), async ({ router, get, all, waitFor, calls }) => {
		const component = router.routesByPath["/system/$address"].options.component as { preload?: () => Promise<void> };
		const load = component.preload ?? (async () => {});
		const held = Promise.withResolvers<void>();
		component.preload = () => held.promise.then(load);
		const mode = get(".search-modes [aria-current=page]").textContent;
		const before = calls.length;
		expect(mode).not.toBe(all(".search-modes a")[0].textContent);
		let arrived: Promise<void>;
		await act(async () => { arrived = router.navigate({ to: "/system/$address", params: { address: "42" } }); });
		expect(router.latestLocation.pathname).toBe("/system/42");
		expect(get(".search-modes [aria-current=page]").textContent).toBe(mode);
		expect(calls).toHaveLength(before);
		held.resolve();
		await act(async () => { await arrived; });
		await waitFor(() => !all(".search-form").length);
	});
});
