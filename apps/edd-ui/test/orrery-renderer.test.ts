import { expect, test } from "bun:test";
import { createRenderer } from "../src/next/orrery/renderer";
import { fitDistance } from "../src/next/orrery/camera";
import { giantStrip, ringStrip, stripLength } from "../src/next/orrery/profiles";
import { Scene } from "../src/next/orrery/scene";
import { readSystem } from "../src/next/orrery/system";
import { singleStar } from "./orrery-fixtures";

/** A graphics card that draws nothing, but keeps the strips it gets and says which layers each program reads. */
function recorder() {
	const strips: Uint8Array[] = [], bodies: { layer?: number; ring?: number }[] = [], rings: number[] = [];
	let layer = -1, first = -1, count = 0;
	const own: Record<string, unknown> = {
		getUniformLocation: (_: object, name: string) => name,
		getParameter: () => 256, getShaderInfoLog: () => "", checkFramebufferStatus: () => "FRAMEBUFFER_COMPLETE",
		isContextLost: () => false,
		texImage3D: (...given: unknown[]) => { strips.push(given.at(-1) as Uint8Array); },
		uniform1f: (name: string, value: number) => { if (name === "layer") layer = value; },
		uniform1i: (name: string, value: number) => { if (name === "ringCount") count = value; },
		uniform4fv: (name: string, values: Float32Array) => { if (name === "rings[0]") first = values[2]!; },
		drawArrays: (kind: string, _: number, points: number) => {
			if (kind !== "TRIANGLE_STRIP" || layer < 0) return;
			if (points > 4) rings.push(layer);
			else bodies.push({ layer, ...count > 0 && { ring: first } });
			layer = -1;
		},
	};
	const gl = new Proxy({}, { get: (_, name: string) => name in own ? own[name] : /^[A-Z]/.test(name) ? name : () => ({}) });
	const canvas = { width: 0, height: 0, getContext: () => gl, addEventListener() {}, removeEventListener() {} } as unknown as HTMLCanvasElement;
	return { canvas, strips, bodies, rings };
}

test("each giant and each ring is drawn with its own strip", () => {
	const { canvas, strips, bodies, rings } = recorder(), renderer = createRenderer(canvas)!;
	const scene = new Scene(readSystem(singleStar)), viewport = { width: 1200, height: 900 };
	scene.rescale({ larger: 0, compressed: 0 });
	scene.move(Date.parse("2026-01-03T00:00:00Z"));
	const { entries } = scene.model, focus = entries.findIndex(entry => entry.kind === "planet" && entry.rings.length);
	const camera = { focus, offset: [0, 0, 0] as const, distance: fitDistance(scene.layout.radius[focus]! / 0.3, viewport, 0), yaw: 40, pitch: 20 };
	const view = scene.view(camera, viewport);
	expect(renderer.draw({ scene, camera, view, viewport, ratio: 1, time: 0, backdrop: 0, star: 1, detail: 1, grown: 1, grid: 0, measured: true, stalks: false, plane: 0, selected: -1, hovered: -1, flat: { share: 0 } } as unknown as Parameters<typeof renderer.draw>[0])).toBe(true);
	const bytes = (strip: Float32Array) => [...strip].map(part => Math.round(255 * Math.min(1, Math.max(0, part))));
	const layerAt = (layer: number) => [...strips.at(-1)!.subarray(layer * stripLength * 4, (layer + 1) * stripLength * 4)];
	const { look, ringLooks } = entries[focus]!;
	const drawn = bodies.find(({ ring }) => ring !== undefined)!;
	expect(layerAt(drawn.layer!)).toEqual(bytes(giantStrip(look)));
	// What casts the shadow on the planet, and what is around it.
	expect(layerAt(drawn.ring!)).toEqual(bytes(ringStrip(ringLooks[0]!)));
	expect(rings.map(layerAt)).toEqual(ringLooks.map(ring => bytes(ringStrip(ring))));
	expect(rings.length).toBeGreaterThan(0);
	renderer.dispose();
});
