import { expect, test } from "bun:test";
import { Window } from "happy-dom";
import { act } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { CommanderView } from "../src/next/commander-view";
import { parseExact } from "../src/next/feeds";
import { credits, heldFor, UnsoldData, unsoldDataPath, unsoldStringKeys, type UnsoldDataView } from "../src/next/unsold-data";

const now = Date.parse("2026-12-20T12:00:00Z");
const text = (view: UnsoldDataView) => {
	const window = new Window();
	window.document.body.innerHTML = renderToStaticMarkup(<UnsoldData view={view} now={now} />);
	return window.document.body;
};
const metric = (body: ReturnType<typeof text>, label: string) => [...body.querySelectorAll(".metrics > div")]
	.find(row => row.querySelector("dt")?.textContent === label)?.querySelector("dd")?.textContent;

/** A synthetic response in the shape of `GET /v1/commander/unsold-data`. */
function response(overrides: { unsold?: object; exploration?: object; exobiology?: object; coverage?: object } = {}) {
	return {
		schema_version: 1,
		unsold: {
			estimated_credits: 1_234_567,
			oldest: { sequence: "9007199254740993", observed_at: "2026-12-18T09:30:00Z" },
			last_death: null,
			discovery_scan_only_systems: 1,
			exploration: {
				systems: 3, bodies: 12, mapped_bodies: 2, estimated_credits: 1_000_000, body_credits: 900_000,
				discovery_scan_credits: 100_000, minimum_credit_bodies: 4, unvalued_bodies: {}, bonus_flags_unknown: 0,
				uncertain_credits: null, possibly_sold_systems: 0, possibly_lost_systems: 0,
				oldest: { sequence: "9007199254740993", observed_at: "2026-12-18T09:30:00Z" },
				...overrides.exploration,
			},
			exobiology: {
				organisms: 2, estimated_credits: 234_567, possible_first_logged_bonus: 938_268,
				unvalued_organisms: {}, logged_flag_unknown: 0,
				oldest: { sequence: "9007199254740995", observed_at: "2026-12-19T10:00:00Z" },
				...overrides.exobiology,
			},
			...overrides.unsold,
		},
		page: { view: "systems", offset: 0, total: 3, next_offset: 1, rows: [] },
		coverage: {
			processed_through: "9007199254740999", received_through: "9007199254740999", transport_gap: false,
			truncated: false, holdings_may_be_overstated: false,
			omitted: { unsold_bodies: 0, invalid_events: 0, unreadable_lines: 0 },
			...overrides.coverage,
		},
		caveat: "Estimates are usually lower than the real payout.",
	} as UnsoldDataView;
}

test("credits and ages keep unknown distinct from zero", () => {
	expect(credits(null)).toBe("Not estimated");
	expect(credits(undefined)).toBe("Not estimated");
	expect(credits(0)).toBe("0 Cr");
	expect(credits("18446744073709551615")).toBe("18,446,744,073,709,551,615 Cr");
	expect(heldFor("2026-12-18T09:30:00Z", now)).toBe("2 d 2 h");
	expect(heldFor("2026-12-20T10:15:00Z", now)).toBe("1 h 45 min");
	expect(heldFor(null, now)).toBe("Unknown (no valid source time)");
	expect(heldFor("not a time", now)).toBe("Unknown (invalid source time)");
	expect(heldFor("2026-12-21T00:00:00Z", now)).toBe("Unknown (future source time)");
});

test("the card shows the total, its age and the separate bonus without warnings when coverage is clean", () => {
	const body = text(response());
	expect(metric(body, "Estimated total")).toBe("1,234,567 Cr");
	expect(metric(body, "Oldest unsold record")).toBe("2026-12-18T09:30:00Z");
	expect(metric(body, "Held for")).toBe("2 d 2 h");
	expect(metric(body, "Uncertain part (possibly sold or lost)")).toBe("None reported");
	expect(metric(body, "Possible first-logged bonus (not guaranteed)")).toBe("938,268 Cr");
	expect(metric(body, "Index")).toBe("Caught up with received records");
	expect(metric(body, "Last death")).toBe("None recorded");
	expect(body.querySelectorAll('[role="note"]')).toHaveLength(0);
	expect(body.textContent).toContain("Exploration · 3 systems · 1,000,000 Cr");
	expect(body.textContent).toContain("Exobiology · 2 samples · 234,567 Cr");
	expect(body.textContent).toContain("Estimates are usually lower than the real payout.");
});

test("nothing held reads as no unsold data, not as zero credits", () => {
	const body = text(response({
		unsold: { estimated_credits: null, oldest: null, discovery_scan_only_systems: 0 },
		exploration: { systems: 0, bodies: 0, mapped_bodies: 0, minimum_credit_bodies: 0, estimated_credits: null, body_credits: null, discovery_scan_credits: null, oldest: null },
		exobiology: { organisms: 0, estimated_credits: null, possible_first_logged_bonus: null, oldest: null },
	}));
	expect(body.textContent).toContain("No unsold data in the captured journal");
	expect(metric(body, "Estimated total")).toBeUndefined();
	expect(body.textContent).toContain("Exploration · 0 systems · None held");
	expect(body.textContent).not.toContain("0 Cr");
});

test("nothing held while the index is behind does not claim the journal has none", () => {
	const body = text(response({
		unsold: { estimated_credits: null, oldest: null },
		exploration: { systems: 0, estimated_credits: null, oldest: null },
		exobiology: { organisms: 0, estimated_credits: null, possible_first_logged_bonus: null, oldest: null },
		coverage: { processed_through: "4", received_through: "5" },
	}));
	expect(body.textContent).toContain("No unsold data processed so far.");
	expect(body.textContent).not.toContain("No unsold data in the captured journal");
	expect(metric(body, "Index")).toBe("Behind received records");
});

test("held items without a value are counted and the total is not estimated", () => {
	const body = text(response({
		unsold: { estimated_credits: null },
		exploration: { systems: 1, estimated_credits: null, body_credits: null, discovery_scan_credits: null, unvalued_bodies: { belt_or_ring: 2 } },
		exobiology: { organisms: 1, estimated_credits: null, possible_first_logged_bonus: null, unvalued_organisms: { species_never_sold: 1 } },
	}));
	expect(metric(body, "Estimated total")).toBe("Not estimated");
	expect(metric(body, "Bodies without a value")).toBe("2");
	expect(metric(body, "Samples without a value")).toBe("1");
	expect(body.textContent).toContain("3 held items have no value and are counted without one, not as zero.");
});

test("uncertainty, gaps, omissions, lag and deaths are reported", () => {
	const body = text(response({
		unsold: { last_death: { evidence: { sequence: "7", observed_at: "2026-12-19T08:00:00Z" }, vehicle: "on_foot", rule: "exploration_possibly_lost" } },
		exploration: { uncertain_credits: 400_000, possibly_lost_systems: 1, possibly_sold_systems: 1 },
		coverage: {
			processed_through: "9007199254740998", received_through: "9007199254740999", transport_gap: true,
			truncated: true, holdings_may_be_overstated: true, omitted: { unreadable_lines: 2, invalid_sales: 1 },
		},
	}));
	expect(metric(body, "Uncertain part (possibly sold or lost)")).toBe("400,000 Cr");
	expect(metric(body, "Possibly lost systems")).toBe("1");
	expect(metric(body, "Possibly sold systems")).toBe("1");
	expect(metric(body, "Index")).toBe("Behind received records");
	expect(metric(body, "Last death")).toBe("2026-12-19T08:00:00Z · On foot · Samples lost; exploration data possibly lost");
	const notes = [...body.querySelectorAll('[role="note"]')].map(note => note.textContent);
	expect(notes).toEqual([
		"Holdings may be overstated: a sale or death may be missing.",
		"A transport gap was detected; records may be missing.",
		"Incomplete: 3 items were omitted by a bound or could not be read.",
	]);
});

test("possibly marked systems without a value report the uncertain part as not estimated", () => {
	const body = text(response({ exploration: { uncertain_credits: null, possibly_lost_systems: 2 } }));
	expect(metric(body, "Uncertain part (possibly sold or lost)")).toBe("Not estimated");
});

test("sequences parse as exact decimal strings", () => {
	const parsed = parseExact<UnsoldDataView>(
		'{"unsold":{"oldest":{"sequence":9007199254740993,"observed_at":null}},"coverage":{"processed_through":9007199254740993}}',
		unsoldStringKeys,
	);
	expect(parsed.unsold?.oldest?.sequence).toBe("9007199254740993");
	expect(parsed.coverage?.processed_through).toBe("9007199254740993");
});

test("Commander reads the unsold-data totals, keeps the last data on failure and names a rebuilding index", async () => {
	const window = new Window({ url: "http://fixture.test/commander" });
	const requests: string[] = [];
	let unsold: () => Response = () => new Response(JSON.stringify(response()));
	const globals = {
		window, document: window.document, IS_REACT_ACT_ENVIRONMENT: true,
		fetch: async (path: string) => {
			requests.push(path);
			if (path === unsoldDataPath) return unsold();
			return new Response(null, { status: 404 });
		},
	};
	const previous = Object.fromEntries(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
	for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { value, writable: true, configurable: true });
	const { createRoot } = await import("react-dom/client");
	const mount = document.createElement("div");
	document.body.append(mount);
	const root = createRoot(mount);
	const card = () => mount.querySelector('section[aria-labelledby="commander-unsold-data"]');
	try {
		await act(async () => {
			root.render(<CommanderView />);
			await Bun.sleep(20);
		});
		expect(requests).toContain("/v1/dashboard/commander/unsold-data");
		expect(requests.filter(path => !path.startsWith("/v1/dashboard/commander/"))).toEqual([]);
		expect(card()?.querySelector("h2")?.textContent).toBe("Unsold data");
		expect(card()?.querySelector('[role="status"]')?.textContent).toBe("Last refresh succeeded");
		expect(card()?.textContent).toContain("1,234,567 Cr");
		expect(mount.querySelector('section[aria-labelledby="commander-context"] [role="status"]')?.textContent)
			.toBe("Unavailable. Retrying automatically.");

		unsold = () => Response.json({ error: "journal_index_rebuilding" }, { status: 503 });
		await act(async () => {
			window.document.dispatchEvent(new window.Event("visibilitychange"));
			await Bun.sleep(20);
		});
		expect(card()?.querySelector('[role="status"]')?.textContent)
			.toBe("Showing last available data · Journal index is catching up. Retrying automatically.");
		expect(card()?.textContent).toContain("1,234,567 Cr");

		// An API without the alias answers 404: only this card says so, and refreshes continue.
		unsold = () => new Response(null, { status: 404 });
		const before = requests.length;
		await act(async () => {
			window.document.dispatchEvent(new window.Event("visibilitychange"));
			await Bun.sleep(20);
		});
		expect(requests.length).toBeGreaterThan(before);
		expect(card()?.querySelector('[role="status"]')?.textContent)
			.toBe("Showing last available data · Not available from this API version.");
		expect(mount.querySelector('section[aria-labelledby="commander-context"] [role="status"]')?.textContent)
			.toBe("Unavailable. Retrying automatically.");
	} finally {
		await act(async () => root.unmount());
		for (const [key, descriptor] of Object.entries(previous)) {
			if (descriptor) Object.defineProperty(globalThis, key, descriptor);
			else delete (globalThis as Record<string, unknown>)[key];
		}
		await window.happyDOM.close();
	}
});
