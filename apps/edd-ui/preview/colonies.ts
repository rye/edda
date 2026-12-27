// A made-up system to plan a colony in, with one construction site of the commander.
import { newPlan, newStep, type Plan, type Step } from "../src/next/colony/plan";
import type { Kept } from "../src/next/commander/colonies/keep";
import type { Body, Depot, Requirement, Site, Station, SystemRecord } from "../src/next/places/api";

const ago = (days: number) => new Date(Date.now() - days * 86_400_000).toISOString();
export const colony = { address: "7207301546810", name: "Ossa Verge" };
const seen = { scanned_at: ago(12) };
const signal = (name: string, count: number) => ({ name, count, ring: null });
const planet = (body_id: number, parent_id: number, label: string, type: string, arrival_ls: number, more: Partial<Body> = {}): Body => ({
	body_id, parent_id, name: `${colony.name} ${label}`, kind: "planet", class: type, arrival_ls, radius_km: 2400, gravity_g: .21, landable: true, volcanism: "none", terraforming: "none", tidally_locked: false, signals: [signal("other", 1)], ...seen, ...more,
} as Body);
const giant = { landable: false, radius_km: 68_000, gravity_g: 2.4 };
const bodies: Body[] = [
	{ body_id: 0, name: `${colony.name} A`, kind: "star", class: "K", arrival_ls: 0, radius_km: 610_000, rings: [{ ordinal: 101, name: `${colony.name} A A Belt`, class: "rocky" }], ...seen } as Body,
	planet(4, 0, "1", "high_metal_content", 38, { tidally_locked: true, volcanism: "major_silicate_magma", signals: [signal("geological", 14)] }),
	planet(5, 0, "2", "rocky", 214),
	planet(6, 5, "2 a", "rocky", 215, { radius_km: 890, gravity_g: .07, signals: [signal("biological", 3)] }),
	planet(7, 0, "3", "earth_like", 463, { ...giant, radius_km: 6_100, gravity_g: .96, terraforming: "none" }),
	{ body_id: 8, parent_id: 0, name: null, kind: "barycenter" } as Body,
	planet(9, 8, "4", "gas_giant_class_i", 1_720, { ...giant, reserve: "pristine", rings: [{ ordinal: 1, name: `${colony.name} 4 A Ring`, class: "icy" }] as never }),
	planet(10, 8, "5", "gas_giant_water_life", 1_744, giant),
	planet(11, 9, "4 a", "rocky_ice", 1_721),
	planet(12, 9, "4 b", "icy", 1_725, { signals: null }),
	{ body_id: 13, parent_id: 0, name: `${colony.name} 6`, kind: "planet", class: "icy", arrival_ls: 5_130, landable: null } as Body,
];
const stations: Station[] = [
	{ id: "3700000021", name: "Calder Reach", type: "outpost", economy: "refinery", body_id: 5, arrival_ls: 214, updated_at: ago(2), services: ["dock", "market"] },
	{ id: "3700000022", name: "Nyx Anchorage H0W-41B", type: "fleet_carrier", updated_at: ago(1) },
];
export const colonyRecord: SystemRecord = { ...colony, position_ly: [431.2, -29.8, 1914.1], updated_at: ago(2), population: 0, star_class: "K", body_count: 10, known_stations: 2, bodies, stations };
/** The same system under another name, where nothing stands. */
export const emptyColony = { address: "7207301546812", name: "Ossa Hollow" };
export const emptyColonyRecord: SystemRecord = { ...JSON.parse(JSON.stringify(colonyRecord).replaceAll(colony.name, emptyColony.name)), ...emptyColony, known_stations: 0, stations: [] };

const need = (display_name: string, required: number, provided: number): Requirement => ({ name: display_name.toLowerCase().replaceAll(" ", ""), display_name, required, provided, remaining: required - provided, payment: 4_000 });
const resources = [need("Steel", 10_212, 6_480), need("Aluminium", 7_104, 7_104), need("CMM Composite", 6_731, 1_152), need("Titanium", 5_802, 0), need("Liquid oxygen", 2_390, 2_390), need("Surface Stabilisers", 604, 0), need("Structural Regulators", 671, 384), need("Survival Equipment", 55, 0)];
const sum = (part: "required" | "provided") => resources.reduce((total, row) => total + row[part], 0);
export const colonySite: Site = {
	market_id: "3700000023", identity: { station_name: "Planetary Construction Site: Dunmore Works", system_name: colony.name, system_address: colony.address }, latest_observation: { observed_at: ago(.6) },
	construction_progress: sum("provided") / sum("required"), construction_complete: false, construction_failed: false, total_remaining: sum("required") - sum("provided"), awaiting_report_after_contribution: false,
};
export const colonyDepot: Depot = { status: "ok", site: colonySite, snapshot: { ...colonySite, evidence: colonySite.latest_observation, resources } };

const day = "2026-01-02T03:04:05.000Z";
/** A plan with IDs that stay the same, so that two windows can have different versions of it. */
export const savedPlan = (more: Partial<Plan> = {}): Plan => ({
	...newPlan(emptyColony, "steel"), id: "one", created_at: day, updated_at: ago(.2),
	steps: [["a", "civilian_outpost"], ["b", "civilian_surface_outpost"], ["c", "refinery_hub"]].map(([id, building]) => ({ ...newStep(building!, 5), id: id! })), ...more,
});
/** A server that keeps plans for as long as it runs, for the account that is signed in. */
export function planServer(plans: Kept[] = [], account = "1", most = 100) {
	const conflict = (now?: Kept) => ({ status: 409, body: { error: "changed_elsewhere", now: now ?? null } });
	return {
		/** What it keeps, which a test can change as another device would. */
		plans,
		answer(path: string, method = "GET", body: Record<string, any> = {}): { status: number; body: unknown } | undefined {
			if (!path.startsWith("/v1/dashboard/colony-plans")) return undefined;
			if (method === "GET") return { status: 200, body: { kept: "account", account, most, plans: this.plans } };
			if (body.account !== account) return { status: 409, body: { error: "other_account" } };
			const id = body.plan?.id ?? body.id, now = this.plans.find(({ plan }) => plan.id === id), others = this.plans.filter(one => one !== now);
			if (path.endsWith("/remove")) {
				if (now && now.revision !== body.was) return conflict(now);
				this.plans = others;
			} else if (now?.revision !== body.revision) {
				if ((now?.revision ?? null) !== body.was) return conflict(now);
				if (!now && others.length >= most) return { status: 409, body: { error: "too_many_colony_plans" } };
				this.plans = [{ revision: body.revision, plan: body.plan }, ...others];
			}
			return { status: 200, body: {} };
		},
	};
}

/** Presses buttons and links by their words, chooses in lists as "label=option", and says what it did not find. */
const does = (...steps: string[]) => `(async () => {
	const visible = element => element.getClientRects().length > 0;
	for (const step of ${JSON.stringify(steps)}) {
		const [label, option] = step.split("=");
		let done = false;
		for (let tries = 0; tries < 75 && !done; tries++) {
			if (option === undefined) {
				const found = [...document.querySelectorAll("main button, main a, main summary")].find(one => visible(one) && !one.disabled && one.textContent.replace(/\\s+/g, " ").trim().startsWith(label));
				if (found) { found.click(); done = true; }
			} else {
				const field = [...document.querySelectorAll("main select, main input")].find(one => visible(one) && (one.labels?.[0]?.textContent ?? one.ariaLabel ?? "").startsWith(label));
				const chosen = field?.tagName === "SELECT" ? [...field.options].find(one => one.text.trim().startsWith(option))?.value : field && option;
				if (chosen !== undefined) {
					Object.getOwnPropertyDescriptor(Object.getPrototypeOf(field), "value").set.call(field, chosen);
					field.dispatchEvent(new Event(field.tagName === "SELECT" ? "change" : "input", { bubbles: true })); done = true;
				}
			}
			await new Promise(next => setTimeout(next, 60));
		}
		if (!done) return ["not found: " + step];
	}
	window.scrollTo(0, 0);
	return [];
})()`;
const start = `/commander?tab=colonies&system=${colony.address}`, empty = `/commander?tab=colonies&system=${emptyColony.address}`, steel = "Start with these 3, Steel", more = "Add these 2, Steel";
/** What a server says that keeps nothing: "long" has a plan that another device changes meanwhile, and "old" one that it can't save. */
export function colonyAnswer(state: string, path: string, method: string, body: Record<string, any>) {
	const server = planServer(["long", "old"].includes(state) ? [{ revision: "a", plan: savedPlan() }, { revision: "b", plan: savedPlan({ id: "two", system: { address: "7207301546999", name: "Marrow Gate" }, goal: "farm", updated_at: ago(3) }) }] : [], "p1");
	if (method !== "GET" && state === "old") return { status: 400, body: { error: "invalid_request" } };
	if (method !== "GET" && state === "long") {
		const plan = savedPlan(), [a, b, c] = plan.steps as [Step, Step, Step];
		server.plans = [{ revision: "c", plan: { ...plan, updated_at: ago(.02), steps: [{ ...a, state: "building" }, b, newStep("satellite", 5), { ...c, body: 7 }], notes: "Steel is cheapest at Calloway Dock.\nBring the big freighter." } }];
	}
	return server.answer(path, method, body)!;
}
const inBrowser = (...plans: Plan[]) => `localStorage.setItem("eddington.colony-plans", ${JSON.stringify(JSON.stringify(plans.map((plan, index) => ({ revision: `r${index}`, plan }))))})`;
export const colonyPages = [
	{ name: "colonies", path: "/commander?tab=colonies" },
	{ name: "colonies-site", path: "/commander?tab=colonies", act: does("What is left, and", "Find the nearest") },
	{ name: "colonies-start", path: start },
	{ name: "colonies-start-empty", path: empty },
	{ name: "colonies-order", path: start, act: does(more) },
	{ name: "colonies-order-empty", path: empty, act: does(steel) },
	{ name: "colonies-left-out", path: start, act: does("Which building is Calder Reach?=Not in", "Start with these 2, Steel") },
	{ name: "colonies-step", path: start, act: does(more, "Calder Reach") },
	{ name: "colonies-stuck", path: empty, act: does("Start from nothing", "Add a building", "Body=2,", "Add: Civilian Outpost", "Add anyway: Tourist Settlement: Small", "Add anyway: Coriolis", "Add anyway: Refinery Hub", "Done") },
	{ name: "colonies-add", path: start, act: does(more, "Add a building", "Body=2,") },
	{ name: "colonies-bodies", path: start, act: does(more, "Bodies") },
	{ name: "colonies-economies", path: start, act: does(more, "Economies", "Why these economies") },
	{ name: "colonies-shopping", path: start, act: does(more, "Shopping list", "For=Everything", "Find the nearest") },
	{ name: "colonies-linked", path: start, act: does(more, "Which building is Dunmore Works?=2. Civilian", "Shopping list") },
	{ name: "colonies-saved", path: "/commander?tab=colonies", state: "long" as const },
	{ name: "colonies-unsaved", path: "/commander?tab=colonies&plan=one", state: "old" as const, act: does("Civilian Outpost", "State=Built") },
	{ name: "colonies-conflict", path: "/commander?tab=colonies&plan=one", state: "long" as const, act: does("Civilian Outpost", "Name=Harrow Point", "State=Built", "Compare and choose") },
	{ name: "colonies-browser", path: "/commander?tab=colonies", as: "open" as const, before: inBrowser(savedPlan()) },
	{ name: "colonies-left", path: "/commander?tab=colonies", state: "empty" as const, before: inBrowser(savedPlan(), savedPlan({ id: "two", system: { address: "1", name: "Marrow Gate" } })) },
];
