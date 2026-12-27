// The way from a found system to its plan, for those with and without a commander.
import { afterEach, beforeEach, expect, test } from "bun:test";
import { act } from "react";
import { emptyColony, emptyColonyRecord } from "../preview/colonies";
import { answerSearch } from "../preview/search";
import { memoryStore, storage } from "../src/next/commander/colonies/store";
import { openCommander } from "./commander-page";

let page: Awaited<ReturnType<typeof openCommander>> | undefined;
beforeEach(() => { storage.current = memoryStore(); });
afterEach(async () => { await page?.close(); page = undefined; });

/** Larger than a number of JavaScript can hold exactly. */
const address = "9223372036854775801";
const others = (name: string | null, commanders?: object[]) => (path: string): object | undefined => {
	if (path === "/v1/dashboard/commanders") return commanders && { commanders };
	if (path.endsWith("/read-systems")) return { systems: [{ ...emptyColonyRecord, address, name }] };
	if (path.endsWith("/galaxy/colonies")) {
		const answer = answerSearch(path, { radius_ly: 100 })!.body as { rows: object[] };
		return { ...answer, rows: [{ ...answer.rows[0], address, name }] };
	}
	return undefined;
};
const text = () => page!.text().replace(/\s+/g, " ");
const link = () => page!.all<HTMLAnchorElement>(".search-card a").find(({ textContent }) => textContent === "Plan this colony");
async function follow() {
	await page!.until(() => link() !== undefined);
	expect(link()!.getAttribute("href")).toBe(`/commander?tab=colonies&system=${address}`);
	await act(async () => link()!.click());
	await page!.until(() => text().includes("Start with these 3, Steel"));
	expect(text()).toContain("Plan a colony");
}

test("a found system opens in the planner, and its plan begins there", async () => {
	page = await openCommander("/search?mode=colonies", undefined, undefined, others(emptyColony.name));
	await follow();
	expect(text()).toContain(`What do you want from ${emptyColony.name}`);
	expect(page.sent.some(body => JSON.parse(body).systems?.[0] === address)).toBeTrue();
	await page.click(page.find("main button", "Start with these 3, Steel"));
	const [plan] = await storage.current.list("0");
	expect([plan!.system.address, plan!.steps.length]).toEqual([address, 3]);
});

test("a system that nobody named can be planned too", async () => {
	page = await openCommander("/search?mode=colonies", undefined, undefined, others(null));
	await follow();
	await page.click(page.find("main button", "Start with these 3, Steel"));
	expect((await storage.current.list("0"))[0]!.system).toEqual({ address, name: `System ${address}` });
});

test("without a commander a plan begins as well, and nothing seems to be broken", async () => {
	page = await openCommander("/search?mode=colonies", undefined, new Map([["all", [400, "commander_required"]]]), others(emptyColony.name, []));
	const answer = globalThis.fetch, asked: string[] = [];
	// As the API answers while nobody has linked a commander. Closing the page takes this back.
	globalThis.fetch = (async (path: string, init?: RequestInit) => {
		if (!path.startsWith("/v1/dashboard/commander/")) return answer(path, init);
		asked.push(path);
		return Response.json({ error: "commander_required" }, { status: 400 });
	}) as typeof fetch;
	await follow();
	expect(asked.some(path => path.includes("/construction?"))).toBeTrue();
	expect(text()).not.toContain("could not be loaded");
	await page.click(page.find("main button", "Start with these 3, Steel"));
	expect((await storage.current.list("0"))[0]!.system.address).toBe(address);
});

test("if the list of commanders could not be read, the plan says what may be missing", async () => {
	page = await openCommander("/search?mode=colonies", undefined, undefined, others(emptyColony.name));
	const answer = globalThis.fetch;
	globalThis.fetch = (async (path: string, init?: RequestInit) => path.startsWith("/v1/dashboard/commander/") ? new Response(null, { status: 500 }) : answer(path, init)) as typeof fetch;
	await follow();
	expect(text()).toContain("Your construction sites could not be loaded, so one that you have here may be missing.");
});
