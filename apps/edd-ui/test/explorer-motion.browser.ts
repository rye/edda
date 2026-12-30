// Browser-only pixel check. Bundle this entry with Bun and load the script
// after <body> on a local page. No server or live galaxy data required.
import { heightSweep } from "./explorer-height-sweep";
import { boundarySweep, boundaryView } from "./explorer-boundary-sweep";
import { project, projection, type Camera } from "../src/next/explorer/camera";
import { ageTable, buildFrame, createFrame, densityTable, frameSources, populatedPixel, unknownPixel, type FrameStyle } from "../src/next/explorer/splat";
import { createGalaxyGL } from "../src/next/explorer/webgl";
import { selectTiles } from "../src/next/explorer/select";
import { cameraOn, starSweep } from "../src/next/explorer/track";
import { layerFromAggregate } from "../src/next/explorer/layers";
import { staleThreshold } from "../src/next/explorer/stale";
import { decodeTile, unknownDay } from "../src/next/explorer/tile-format";
import { ageCases, ageView } from "./explorer-age-colors";
import { buildPyramid, dayOf, encodeAggregate, fixtureMidnight, syntheticGalaxy } from "./explorer-fixtures";

const canvas = document.createElement("canvas");
const gpu = createGalaxyGL(canvas);
if (!gpu) throw new Error("WebGL2 floating-point rendering unavailable");
const gl = canvas.getContext("webgl2")!;
const viewport = { width: 400, height: 300 };
const image = new Uint8Array(16 * 16 * 4);
const checks = [];

// Far from the origin the eye moves by less than a float32 ULP during
// a slow zoom. The star must still follow its double-precision projection.
for (const z of [0, 90_000]) {
	const star = { x: 48_000, y: 50, z };
	const target = { x: star.x - 0.5, y: star.y, z: z + 0.25 };
	const pyramid = buildPyramid([{ ...star, address: 1n, seenDay: 10, flags: 0 }]);
	const tile = pyramid.lookup("0/0/0");
	if (tile === "absent") throw new Error("Missing root");
	const frame = buildFrame(createFrame(), frameSources(pyramid.manifest, [{ tile, key: tile.key, hidden: 0, points: 1 }]),
		{ layer: "realistic", threshold: null });
	let error = 0, jump = 0, lastX = 0, lastY = 0;
	for (let i = 0; i <= 360; i++) {
		const t = i / 360;
		const camera: Camera = { mode: "3d", target, distance: 4 + 2 * Math.cos(t * 2 * Math.PI), pitch: 33, yaw: 45 + 30 * t };
		const point = project(projection(camera, viewport), star)!;
		if (!gpu.draw(frame, camera, viewport, 1)) throw new Error("Draw failed");
		const x = Math.round(point.x) - 8, y = Math.round(viewport.height - point.y) - 8;
		gl.readPixels(x, y, 16, 16, gl.RGBA, gl.UNSIGNED_BYTE, image);
		let mass = 0, mx = 0, my = 0;
		for (let j = 0; j < image.length / 4; j++) {
			// Use the local sky at the edge of this scanline. At close
			// range its brightness varies with galactic latitude.
			const light = Math.max(0, image[j * 4] - image[(j >> 4) * 64]);
			mass += light;
			mx += light * (x + j % 16 + 0.5);
			my += light * (viewport.height - y - Math.floor(j / 16) - 0.5);
		}
		if (mass === 0 || gl.getError() !== gl.NO_ERROR) throw new Error("Missing star");
		const dx = mx / mass - point.x, dy = my / mass - point.y;
		error = Math.max(error, Math.hypot(dx, dy));
		if (i) jump = Math.max(jump, Math.hypot(dx - lastX, dy - lastY));
		lastX = dx;
		lastY = dy;
	}
	checks.push({ z, error, jump });
}
// Compare the actual pixels on both halves of a warm sweep. Reuse the
// same mutable frame so repartitioning and re-uploading it are exercised.
const pyramid = buildPyramid(syntheticGalaxy(30_000), { leafCap: 128 });
const root = pyramid.lookup("0/0/0");
if (root === "absent" || root.kind !== "aggregate") throw new Error("Missing disk");
const dust = layerFromAggregate(pyramid.manifest, root);
const frame = createFrame();
const inbound: Uint8Array[] = [];
let previous = "", transitions = 0, changedPixels = 0;
for (let ms = 0; ms <= 72_000; ms += 500) {
	const camera = cameraOn(starSweep, ms);
	const { draws } = selectTiles(pyramid.manifest, camera, viewport, pyramid.lookup);
	const sources = frameSources(pyramid.manifest, draws);
	const signature = draws.map(d => d.key + ":" + d.hidden).join(",");
	if (signature !== previous) {
		buildFrame(frame, sources, { layer: "realistic", threshold: null, yRange: pyramid.manifest.y });
		if (previous) transitions++;
		previous = signature;
	}
	if (!gpu.draw({ ...frame, sources }, camera, viewport, 1, dust)) throw new Error("Sweep failed");
	const pixels = new Uint8Array(viewport.width * viewport.height * 4);
	gl.readPixels(0, 0, viewport.width, viewport.height, gl.RGBA, gl.UNSIGNED_BYTE, pixels);
	if (ms === 0) {
		// A tile fade uses both history textures. After releasing them,
		// the next draw must still be able to upload the disc outline.
		const history = gpu.tileImages();
		if (!history) throw new Error("Missing disc fade textures");
		history.save(0);
		history.save(1);
		history.mix(0.5);
		history.dispose();
		// Both haze resolutions must already be complete before the first
		// turn. A status check here can block on the preceding full draw.
		const check = gl.checkFramebufferStatus;
		const settled = gl.getParameter(gl.TEXTURE_BINDING_2D);
		let checks = 0;
		gl.checkFramebufferStatus = target => { checks++; return check.call(gl, target); };
		try {
			const textures = new Set<WebGLTexture>();
			for (const moving of [true, false, true, false]) {
				if (!gpu.draw(frame, camera, viewport, 1, dust, moving)) throw new Error("Resolution change failed");
				const texture = gl.getParameter(gl.TEXTURE_BINDING_2D);
				if (!texture || (texture === settled) === moving) throw new Error("Wrong haze resolution");
				textures.add(texture);
			}
			if (checks || textures.size !== 2) throw new Error("Motion rebuilt a haze target");
			const returned = new Uint8Array(pixels.length);
			gl.readPixels(0, 0, viewport.width, viewport.height, gl.RGBA, gl.UNSIGNED_BYTE, returned);
			if (returned.some((value, i) => value !== pixels[i])) throw new Error("Motion changed settled pixels");
		} finally {
			gl.checkFramebufferStatus = check;
		}
	}
	if (gl.getError() !== gl.NO_ERROR) throw new Error("Pixel read failed");
	if (ms < 36_000) inbound.push(pixels);
	if (ms > 36_000) {
		const first = inbound.pop()!;
		for (let i = 0; i < pixels.length; i += 4) {
			// Ignore a rounding step in individual channels.
			if (Math.abs(first[i] - pixels[i]) > 1 || Math.abs(first[i + 1] - pixels[i + 1]) > 1 ||
				Math.abs(first[i + 2] - pixels[i + 2]) > 1) changedPixels++;
		}
	}
}
// Exercise format changes on one live context. Saturate the density
// ramp with a compact mixed-age aggregate, then sample individual stars.
const target = { x: 0.25, y: 0, z: 0.25 };
const today = dayOf(fixtureMidnight);
const mixed = buildPyramid(Array.from({ length: 256 }, (_, i) => ({
	...target, address: BigInt(i + 1), flags: 0, seenDay: i < 64 ? unknownDay : i < 128 ? today : today - 900,
})), { leafCap: 1 });
const known = buildPyramid([{ ...target, address: 1n, flags: 3, seenDay: today - 900 }]);
const undated = buildPyramid([{ ...target, address: 1n, flags: 3, seenDay: unknownDay }]);
const threshold = staleThreshold(mixed.manifest, 12)!;
const readout = { width: 401, height: 301 };
const pixel = new Uint8Array(4);
// Compare a single resolved star above its local sky at fixed pitch.
// At these distances the isolated root star already has maximum spacing.
const lone = [...known.tiles.values()][0];
const single = buildFrame(createFrame(), frameSources(known.manifest, [{ tile: lone, key: lone.key, hidden: 0, points: 1 }]),
	{ layer: "realistic", threshold: null });
const lightAt = (distance: number, pitch: number) => {
	const pose: Camera = { mode: "3d", target, distance, pitch, yaw: 0 };
	if (!gpu.draw(single, pose, readout, 1)) throw new Error("Lighting draw failed");
	const row = new Uint8Array(41 * 4);
	gl.readPixels(180, 150, 41, 1, gl.RGBA, gl.UNSIGNED_BYTE, row);
	const sky = row[0];
	let star = 0;
	for (let i = 0; i < row.length; i += 4) star += row[i] - sky;
	return { sky, star };
};
const nearLight = lightAt(60, 5), farLight = lightAt(250, 5);
if (farLight.sky !== 7 || nearLight.sky <= lightAt(60, 89.9).sky || nearLight.sky > 35 || nearLight.star < farLight.star * 1.15)
	throw new Error("Close sky or star brightness outside expected range");
for (const mode of ["2d", "3d"] as const) {
	const check = (data: typeof mixed, style: FrameStyle, expected: number, share = 1) => {
		const tile = [...data.tiles.values()].find(tile => tile.level === (data === mixed ? 12 : 0))!;
		const sources = frameSources(data.manifest, [{ tile, key: tile.key, hidden: 0, points: tile.count }]);
		const camera = { mode, target, distance: data === mixed ? 260 : 40, pitch: 55, yaw: 22 };
		if (!gpu.draw(buildFrame(frame, sources, style), camera, readout, 1)) throw new Error("Layer draw failed");
		gl.readPixels(200, 150, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
		if (gl.getError() !== gl.NO_ERROR) throw new Error("Layer read failed");
		for (let c = 0; c < 3; c++) {
			const value = ((expected >>> (8 * c)) & 255) * share + ((unknownPixel >>> (8 * c)) & 255) * (1 - share);
			if (Math.abs(pixel[c] - value) > 3) throw new Error(`${mode} ${frame.mode} channel ${c}: expected ${value}, got ${pixel}`);
		}
	};
	check(mixed, { layer: "density", threshold: null }, densityTable[255]);
	check(mixed, { layer: "age", threshold: null }, ageTable[Math.round(255 * 6 / 11)], 0.75);
	check(mixed, { layer: "density", threshold }, ageTable[170], 0.75);
	check(known, { layer: "density", threshold: null }, populatedPixel);
	check(known, { layer: "age", threshold: null }, ageTable[Math.round(255 * 9 / 11)]);
	check(known, { layer: "density", threshold }, ageTable[255]);
	check(undated, { layer: "age", threshold }, unknownPixel);
}
// The colors of both age readings, from the same fixtures and written-out
// colors as the CPU test.
const ageChecks = ageCases();
for (const { name, source, style, camera, color } of ageChecks) {
	if (!gpu.draw(buildFrame(frame, [source], style), camera, ageView, 1)) throw new Error("Age color draw failed");
	gl.readPixels(200, 150, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, pixel);
	if (gl.getError() !== gl.NO_ERROR) throw new Error("Age color read failed");
	if (color.some((value, c) => Math.abs(pixel[c] - value) > 3)) throw new Error(`${name}: expected ${color}, got ${pixel}`);
}
document.body.append(JSON.stringify({ ageColors: ageChecks.length }));
// A single tall, narrow cell should have structure on both sides of its
// mean when seen edge-on. Measure a vertical strip through its center.
const column = decodeTile(encodeAggregate({ level: 4, x: 8, z: 4 }, 1, [
	{ index: 0, systems: 20_000, ages: [20_000], populated: 0, meanY: 0, stdY: 900 },
]));
buildFrame(frame, frameSources(pyramid.manifest, [{ tile: column, key: column.key, hidden: 0, points: 1 }]),
	{ layer: "realistic", threshold: null });
const profile = (pitch: number, moving = false) => {
	const camera: Camera = { mode: "3d", target: { x: 64, y: 0, z: 64 }, distance: 12_000, pitch, yaw: 0 };
	if (!gpu.draw(frame, camera, readout, 1, undefined, moving)) throw new Error("Tilt draw failed");
	const strip = new Uint8Array(101 * 4);
	gl.readPixels(200, 100, 1, 101, gl.RGBA, gl.UNSIGNED_BYTE, strip);
	if (gl.getError() !== gl.NO_ERROR) throw new Error("Tilt read failed");
	return strip.filter((_, i) => i % 4 === 0);
};
const edge = profile(5);
for (const side of [edge.slice(0, 51).reverse(), edge.slice(50)]) {
	let low = side[0], rise = 0;
	for (const red of side) {
		low = Math.min(low, red);
		rise = Math.max(rise, red - low);
	}
	if (rise < 5) throw new Error("Missing off-plane haze structure");
}
for (const pitch of [15, 30, 60, 89.9]) {
	const moving = profile(pitch, true);
	if (moving[50] < 30 || canvas.width !== readout.width || canvas.height !== readout.height) throw new Error("Missing or resized moving haze");
}
if (profile(5).some((v, i) => v !== edge[i])) throw new Error("Unstable haze after tilt");
// Fading between finished maps must not resubmit the cloud, move it or
// leave the history textures bound on the next ordinary draw.
const images = gpu.tileImages();
if (!images) throw new Error("Missing fade textures");
images.save(0);
const top = profile(89.9);
images.save(1);
for (const share of [0, 0.5, 1]) {
	images.mix(share);
	const strip = new Uint8Array(101 * 4);
	gl.readPixels(200, 100, 1, 101, gl.RGBA, gl.UNSIGNED_BYTE, strip);
	if (gl.getError() !== gl.NO_ERROR) throw new Error("Fade read failed");
	if (edge.some((v, i) => Math.abs(strip[i * 4] - (v + (top[i] - v) * share)) > 1)) throw new Error("Wrong fade color");
}
images.dispose();
if (profile(5).some((v, i) => v !== edge[i])) throw new Error("Fade changed subsequent draw");
const heights = heightSweep((frame, camera) => {
	if (!gpu.draw(frame, camera, viewport, 1)) throw new Error("Height sweep draw failed");
	const rgba = new Uint8Array(viewport.width * viewport.height * 4);
	gl.readPixels(0, 0, viewport.width, viewport.height, gl.RGBA, gl.UNSIGNED_BYTE, rgba);
	if (gl.getError() !== gl.NO_ERROR) throw new Error("Height sweep read failed");
	return rgba;
});
document.body.append(JSON.stringify(heights));
const boundaryPixels = new Uint8Array(boundaryView.width * boundaryView.height * 4);
const boundaries = boundarySweep((frame, camera) => {
	if (!gpu.draw(frame, camera, boundaryView, 1)) throw new Error("Boundary draw failed");
	gl.readPixels(0, 0, boundaryView.width, boundaryView.height, gl.RGBA, gl.UNSIGNED_BYTE, boundaryPixels);
	if (gl.getError() !== gl.NO_ERROR) throw new Error("Boundary read failed");
	return boundaryPixels;
});
document.body.append(JSON.stringify(boundaries));
gpu.dispose();
document.body.append(JSON.stringify({ transitions, changedPixels }));
if (transitions < 20 || changedPixels) throw new Error("Unstable round trip");
document.body.append(JSON.stringify(checks));
if (checks.some(check => check.error > 0.1 || check.jump > 0.1)) throw new Error("Subpixel movement exceeded 0.1 px");
document.body.append(" PASS");
