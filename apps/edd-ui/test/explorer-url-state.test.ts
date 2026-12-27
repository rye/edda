import { expect, test } from "bun:test";
import { decodeViewState, encodeViewParams, encodeViewSearch, sameView, type ViewState } from "../src/next/explorer/url-state";

const months = [1, 2, 3, 4, 6, 9, 12, 18, 24, 36, 60];
const defaults: ViewState = {
	camera: { mode: "2d", target: { x: 0, y: 0, z: 32768 }, distance: 150_000, yaw: 0, pitch: 45 },
	age: null, layer: "density", system: null,
};

test("decodes the design's example parameters", () => {
	const { state, rewrite } = decodeViewState("m=3d&t=25.2,-20.9,25899.9&d=1200&yaw=35&pitch=40&age=12&layer=age&system=18446744073709551615", defaults, months);
	expect(rewrite).toBe(false);
	expect(state).toEqual({
		camera: { mode: "3d", target: { x: 25.2, y: -20.9, z: 25899.9 }, distance: 1200, yaw: 35, pitch: 40 },
		age: 12, layer: "age", system: "18446744073709551615",
	});
	expect(String(encodeViewParams(state))).toBe("m=3d&t=25.2%2C-20.9%2C25899.9&d=1200&yaw=35&pitch=40&age=12&layer=age&system=18446744073709551615");
});

test("round-trips rounded state through params and router objects", () => {
	const state: ViewState = {
		camera: { mode: "3d", target: { x: 25.2149, y: -0.04, z: -1234.567 }, distance: 2.04, yaw: 359.97, pitch: -12.345 },
		age: 60, layer: "density", system: "10477373803",
	};
	const search = encodeViewSearch(state);
	expect(search).toEqual({ m: "3d", t: "25.2,0,-1234.6", d: 2, yaw: 0, pitch: -12.3, age: 60, layer: "density", system: "10477373803" });
	// The realistic view is the default and is left out.
	expect(encodeViewSearch({ ...state, layer: "realistic" }).layer).toBeUndefined();
	expect(decodeViewState(encodeViewSearch({ ...state, age: null, layer: "potential" }), defaults, months).state.layer).toBe("potential");
	for (const input of [encodeViewParams(state), search, `?${encodeViewParams(state)}`.slice(1)]) {
		const decoded = decodeViewState(input, defaults, months);
		expect(decoded.rewrite).toBe(false);
		expect(sameView(decoded.state, state)).toBe(true);
		expect(encodeViewSearch(decoded.state)).toEqual(search);
	}
	// Unrelated parameters survive.
	expect(encodeViewParams(state, new URLSearchParams("tab=x&m=2d")).get("tab")).toBe("x");
});

test("bad values fall back to defaults and ask for a rewrite", () => {
	const cases = [
		"m=4d", "t=1,2", "t=1,2,x", "t=1,2,300000", "d=1", "d=500000", "d=abc", "yaw=720", "pitch=2", "pitch=95",
		"age=5", "age=-12", "layer=heat", "system=0", "system=18446744073709551616", "system=12a",
	];
	for (const query of cases) {
		const { state, rewrite } = decodeViewState(query, defaults, months);
		expect(rewrite, query).toBe(true);
		expect(state, query).toEqual(defaults);
	}
	expect(decodeViewState("", defaults, months)).toEqual({ state: defaults, rewrite: false });
	expect(decodeViewState("d=1200.04", defaults, months)).toMatchObject({ rewrite: true, state: { camera: { distance: 1200 } } });
	expect(decodeViewState({ d: 1200, system: 5 }, defaults).state.system).toBe("5");
});
