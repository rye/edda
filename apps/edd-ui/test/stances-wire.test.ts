// Offline checks of the generated GET contract, independent of account storage.
import { expect, test } from "bun:test";
import { parseExact } from "../src/next/feeds";
import { readStances } from "../src/next/stances/api";
import { isStancesResponse } from "../src/next/stances/wire.generated";
import { isExample } from "./fixtures/stances-example.generated";
import exported from "./fixtures/stances-wire.generated.json";

test("Rust serialization fixtures pass the generated validator", () => {
	const [browser, empty, full] = exported.fixtures;
	for (const fixture of exported.fixtures) expect(isStancesResponse(fixture)).toBe(true);
	expect(browser).not.toHaveProperty("stances");
	expect(browser).not.toHaveProperty("account");
	expect(empty.stances).toEqual([]);
	expect(full.stances?.map(stance => stance.side)).toEqual(["support", "neither", "oppose"]);
	// A mixed-version dashboard ignores new additive fields.
	expect(isStancesResponse({ ...full, futureField: true })).toBe(true);
	expect(isStancesResponse({ ...full, stances: [{ ...full.stances?.[0], futureField: true }] })).toBe(true);
});

test("malformed successful payloads are rejected, not silently treated as an empty list", () => {
	const full = exported.fixtures[2];
	const { stances, ...withoutList } = full;
	const { account: _account, ...withoutAccount } = full;
	for (const invalid of [
		withoutList, withoutAccount, { ...full, kept: "elsewhere" },
		{ ...full, stances: [{ kind: "power", name: "test", side: "love" }] },
		{ ...full, most: "200" }, { ...full, most: -1 }, { ...full, most: 1.5 },
		{ ...full, stances: null }, { ...full, commander: 2 }, null,
	]) expect(isStancesResponse(invalid)).toBe(false);
	expect(stances).toBeDefined();
});

test("the actual GET reader rejects bad successes and keeps its HTTP fallbacks", async () => {
	const before = globalThis.fetch;
	const fetch = (status: number, value: unknown) => {
		globalThis.fetch = (() => Promise.resolve(new Response(JSON.stringify(value), { status }))) as unknown as typeof globalThis.fetch;
	};
	try {
		const full = exported.fixtures[2];
		if (!isStancesResponse(full) || full.kept !== "account") throw new Error("Invalid Rust fixture");
		fetch(200, full);
		expect(await readStances(new AbortController().signal)).toEqual(full);
		fetch(200, { kept: "account", account: "synthetic", commander: "one", most: 200 });
		await expect(readStances(new AbortController().signal)).rejects.toThrow("Invalid stances response");
		// Raw JSON is important: the legacy parser may turn an unsafe number
		// into a decimal string, making a malformed wire shape appear valid.
		globalThis.fetch = (() => Promise.resolve(new Response(
			'{"kept":"account","account":9007199254740993,"commander":"one","most":200,"stances":[]}',
			{ status: 200 },
		))) as unknown as typeof globalThis.fetch;
		await expect(readStances(new AbortController().signal)).rejects.toThrow("Invalid stances response");
		fetch(404, { error: "not_found" });
		expect(await readStances(new AbortController().signal)).toBeNull();
		fetch(400, { error: "commander_required" });
		expect(await readStances(new AbortController().signal)).toBeNull();
	} finally {
		globalThis.fetch = before;
	}
});

test("schema generation distinguishes null, absent, tagged variants, and exact wire strings", () => {
	const [absent, present, empty] = exported.examples;
	for (const fixture of exported.examples) expect(isExample(fixture)).toBe(true);
	expect(absent).not.toHaveProperty("optional");
	expect(absent.nullable).toBeNull();
	expect(present.optional).toBe("yes");
	expect(isExample({ ...absent, nullable: undefined })).toBe(false);
	expect(isExample({ ...absent, optional: null })).toBe(false);
	expect(isExample({ ...absent, decimalId: 5 })).toBe(false);
	// The Rust wire fixture serializes this value as a decimal string.
	expect(absent.decimalId).toBe("9007199254740993");
	expect(isExample(JSON.parse('{"kind":"with_details","decimalId":9007199254740993,"nullable":null}'))).toBe(false);
	// A separate legacy normalization can preserve an unsafe numeric token
	// without first passing it through JS Number. It is not the Rust wire shape.
	const normalized = parseExact<unknown>('{"kind":"with_details","decimalId":9007199254740993,"nullable":null}', new Set(["decimalId"]));
	expect(normalized).toEqual(absent);
	expect(isExample(normalized)).toBe(true);
	expect(empty.kind).toBe("empty");
});
