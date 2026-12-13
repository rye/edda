// CPU splat renderer ("Renderer"): world points → Float32Array accumulation
// → RGBA through color lookup tables. Pure functions over caller-owned
// buffers; hot loops allocate nothing.
import { rampStops } from "../density-map";
import { projection, scaleAt, unproject, type Camera, type ScreenPoint, type Vec3, type Viewport } from "./camera";
import { ageValue, cellAt, cellCenter, cellQuadrant, layerFromAggregate, staleCount, unknownCount, type AgeThreshold, type CellLayer } from "./layers";
import type { DrawTile } from "./select";
import { dayMs, tileEdge, unknownDay, type LeafTile, type Manifest } from "./tile-format";
import type { Layer } from "./url-state";

export type FrameSource =
	| { kind: "cells"; key: string; layer: CellLayer; hidden: number }
	| { kind: "points"; key: string; tile: LeafTile; edgeLy: number; centerX: number; centerZ: number; dayEpochMs: number; edgeDays: readonly number[] };

/** `density`: weight = systems. `stale`: weight = stale systems, others dim. `age`: color by age on a sequential ramp. */
export type FrameMode = "density" | "stale" | "age";
export interface FrameStyle {
	layer: Layer;
	threshold: AgeThreshold | null;
	/** Aggregate samples are clamped to this height range (the manifest's). */
	yRange?: { min: number; max: number };
}

export const frameMode = ({ layer, threshold }: Pick<FrameStyle, "layer" | "threshold">): FrameMode =>
	layer === "age" ? "age" : threshold ? "stale" : "density";

/** Draw sources for a selection, in selection order. */
export function frameSources(manifest: Manifest, draws: readonly DrawTile[]): FrameSource[] {
	return draws.map(({ key, tile, hidden }) => {
		if (tile.kind === "aggregate") return { kind: "cells", key, layer: layerFromAggregate(manifest, tile), hidden };
		const edgeLy = tileEdge(manifest, tile.level);
		return {
			kind: "points", key, tile, edgeLy, dayEpochMs: manifest.dayEpochMs, edgeDays: manifest.ageEdgeDays,
			centerX: manifest.root.x0 + (tile.x + 0.5) * edgeLy, centerZ: manifest.root.z0 + (tile.z + 0.5) * edgeLy,
		};
	});
}

export const gridSource = (layer: CellLayer): FrameSource => ({ kind: "cells", key: layer.key, layer, hidden: 0 });

/**
 * World points with up to three weight channels:
 * density `[systems]`, stale `[stale, other]`, age `[systems, known, known × age]`.
 */
export interface Frame {
	mode: FrameMode;
	channels: number;
	count: number;
	x: Float32Array;
	y: Float32Array;
	z: Float32Array;
	c0: Float32Array;
	c1: Float32Array;
	c2: Float32Array;
	/** Leaf record or cell record index of each point. */
	record: Int32Array;
	sources: FrameSource[];
	/** Point range `[start[s], end[s])` of source `s`. */
	start: Int32Array;
	end: Int32Array;
}

export function createFrame(): Frame {
	return {
		mode: "density", channels: 1, count: 0, sources: [],
		x: new Float32Array(0), y: new Float32Array(0), z: new Float32Array(0),
		c0: new Float32Array(0), c1: new Float32Array(0), c2: new Float32Array(0),
		record: new Int32Array(0), start: new Int32Array(0), end: new Int32Array(0),
	};
}

export const maxSamplesPerCell = 6;
/** Samples for a cell of `systems`: grows with the logarithm of the count. */
export const samplesFor = (systems: number) => systems <= 1 ? 1 : Math.min(maxSamplesPerCell, 1 + Math.floor(Math.log2(systems) / 2));

function grow(frame: Frame, capacity: number) {
	if (frame.x.length >= capacity) return;
	const size = Math.max(capacity, frame.x.length * 2, 1024);
	frame.x = new Float32Array(size);
	frame.y = new Float32Array(size);
	frame.z = new Float32Array(size);
	frame.c0 = new Float32Array(size);
	frame.c1 = new Float32Array(size);
	frame.c2 = new Float32Array(size);
	frame.record = new Int32Array(size);
}

/** FNV-1a of a string, for per-source sample seeds. */
function hashKey(key: string) {
	let hash = 0x811c9dc5;
	for (let i = 0; i < key.length; i++) hash = Math.imul(hash ^ key.charCodeAt(i), 0x01000193);
	return hash >>> 0;
}

/** Stateless 32-bit mix → [0, 1). */
function unit(seed: number) {
	let t = seed >>> 0;
	t = Math.imul(t ^ (t >>> 16), 0x7feb352d);
	t = Math.imul(t ^ (t >>> 15), 0x846ca68b);
	return ((t ^ (t >>> 16)) >>> 0) / 4294967296;
}

/**
 * Fills `frame` from sources: leaf systems at their own positions, each
 * aggregate cell as `samplesFor(count)` samples jittered across the cell
 * and around its mean Y by its deviation (a fixed sequence per cell), each
 * with an equal share of the cell's weight. Hidden quadrants are skipped.
 */
export function buildFrame(frame: Frame, sources: readonly FrameSource[], style: FrameStyle): Frame {
	const mode = frameMode(style);
	const threshold = style.threshold;
	const minY = style.yRange?.min ?? -Infinity, maxY = style.yRange?.max ?? Infinity;
	let total = 0;
	for (const source of sources) {
		if (source.kind === "points") total += source.tile.count;
		else {
			const { layer, hidden } = source;
			for (let i = 0; i < layer.count; i++) if (!(hidden & 1 << cellQuadrant(layer, i))) total += samplesFor(layer.systems[i]);
		}
	}
	grow(frame, total);
	if (frame.start.length < sources.length) {
		frame.start = new Int32Array(sources.length);
		frame.end = new Int32Array(sources.length);
	}
	const { x, y, z, c0, c1, c2, record } = frame;
	let n = 0;
	sources.forEach((source, s) => {
		frame.start[s] = n;
		if (source.kind === "points") {
			const { tile, dayEpochMs, edgeDays } = source;
			const edgeDay = threshold ? Math.ceil((threshold.edgeMs - dayEpochMs) / dayMs) : 0;
			const buckets = edgeDays.length;
			const positions = tile.positions, days = tile.seenDays;
			for (let i = 0; i < tile.count; i++, n++) {
				x[n] = positions[3 * i];
				y[n] = positions[3 * i + 1];
				z[n] = positions[3 * i + 2];
				record[n] = i;
				const day = days[i];
				if (mode === "density") c0[n] = 1;
				else if (mode === "stale") {
					const stale = day !== unknownDay && day < edgeDay;
					c0[n] = stale ? 1 : 0;
					c1[n] = stale ? 0 : 1;
				} else {
					c0[n] = 1;
					if (day === unknownDay) c1[n] = c2[n] = 0;
					else {
						let bucket = 0;
						while (bucket < buckets && day < edgeDays[bucket]) bucket++;
						c1[n] = 1;
						c2[n] = bucket / buckets;
					}
				}
			}
		} else {
			const { layer, hidden } = source;
			const seed = hashKey(source.key);
			const width = layer.width, size = layer.cellLy;
			for (let i = 0; i < layer.count; i++) {
				if (hidden & 1 << cellQuadrant(layer, i)) continue;
				const systems = layer.systems[i];
				const samples = samplesFor(systems);
				const share = 1 / samples;
				let w0 = systems, w1 = 0, w2 = 0;
				if (mode === "stale") {
					const stale = threshold ? staleCount(layer, i, threshold) : 0;
					w0 = stale;
					w1 = systems - stale;
				} else if (mode === "age") {
					const known = systems - unknownCount(layer, i);
					const value = known > 0 ? (threshold && layer.ages ? staleCount(layer, i, threshold) / known : ageValue(layer, i)) : 0;
					w1 = known;
					w2 = known * value;
				}
				const minX = layer.originX + layer.cellX[i] * size, minZ = layer.originZ + layer.cellZ[i] * size;
				const mean = layer.meanY[i], deviation = layer.stdY[i];
				const cellSeed = (seed ^ Math.imul(layer.cellZ[i] * width + layer.cellX[i] + 1, 0x9e3779b1)) >>> 0;
				for (let k = 0; k < samples; k++, n++) {
					const base = Math.imul(cellSeed + k * 5, 0x85ebca6b);
					x[n] = minX + unit(base + 1) * size;
					z[n] = minZ + unit(base + 2) * size;
					const gauss = (unit(base + 3) + unit(base + 4) + unit(base + 5) - 1.5) * 2;
					const height = mean + deviation * gauss;
					y[n] = height < minY ? minY : height > maxY ? maxY : height;
					record[n] = i;
					c0[n] = w0 * share;
					c1[n] = w1 * share;
					c2[n] = w2 * share;
				}
			}
		}
		frame.end[s] = n;
	});
	frame.mode = mode;
	frame.channels = mode === "density" ? 1 : mode === "stale" ? 2 : 3;
	frame.count = n;
	frame.sources = [...sources];
	return frame;
}

// Colors.

export const background = "#0c1622";
/** Warm accent for stale systems, dark to light. */
export const staleStops = ["#5c2410", "#a3401a", "#e06a28", "#ff9a3c", "#ffd08a"];
/** Dimmed context in stale mode. */
export const dimStops = ["#152433", "#1d3245", "#2b465c"];
/** Sequential age ramp, newest (dark violet) to oldest (yellow). */
export const ageStops = ["#3b2a6b", "#7a3a8c", "#c0466f", "#f07a4a", "#fbd46d"];
export const unknownColor = "#6b7785";

const channelsOf = (hex: string) => [1, 3, 5].map(offset => parseInt(hex.slice(offset, offset + 2), 16));
const pack = (r: number, g: number, b: number) => (r | g << 8 | b << 16 | 0xff << 24) >>> 0;

/** 256-entry packed RGBA table: entry 0 is the background, 1–255 the ramp. */
export function lookupTable(stops: readonly string[], withBackground = true) {
	const table = new Uint32Array(256);
	const colors = stops.map(channelsOf);
	const [r0, g0, b0] = channelsOf(background);
	for (let i = 0; i < 256; i++) {
		if (withBackground && i === 0) {
			table[0] = pack(r0, g0, b0);
			continue;
		}
		const t = withBackground ? (i - 1) / 254 : i / 255;
		const position = t * (colors.length - 1);
		const left = Math.min(Math.floor(position), colors.length - 2);
		const mix = position - left;
		const [r, g, b] = [0, 1, 2].map(c => Math.round(colors[left][c] + mix * (colors[left + 1][c] - colors[left][c])));
		table[i] = pack(r, g, b);
	}
	return table;
}

export const densityTable = lookupTable(rampStops);
export const staleTable = lookupTable(staleStops);
export const dimTable = lookupTable(dimStops);
export const ageTable = lookupTable(ageStops, false);
export const backgroundPixel = densityTable[0];

// Splatting.

export interface SplatState {
	/** Device pixels. */
	width: number;
	height: number;
	channels: number;
	/** Interleaved accumulation, `channels` floats per pixel. */
	accum: Float32Array;
	/** RGBA bytes for `ImageData`. */
	image: Uint8ClampedArray<ArrayBuffer>;
	/** The same bytes as packed little-endian RGBA. */
	pixels: Uint32Array;
}

export function createSplatState(): SplatState {
	const image = new Uint8ClampedArray(new ArrayBuffer(0));
	return { width: 0, height: 0, channels: 1, accum: new Float32Array(0), image, pixels: new Uint32Array(image.buffer) };
}

function resize(state: SplatState, width: number, height: number, channels: number) {
	const pixels = width * height;
	if (state.accum.length < pixels * channels) state.accum = new Float32Array(pixels * channels);
	if (state.width !== width || state.height !== height) {
		state.image = new Uint8ClampedArray(new ArrayBuffer(pixels * 4));
		state.pixels = new Uint32Array(state.image.buffer);
	}
	state.width = width;
	state.height = height;
	state.channels = channels;
	state.accum.fill(0, 0, pixels * channels);
}

/** Kernel radius in CSS pixels: 0 one pixel, 1 a plus, 2 a disc. */
export const pointRadius = (spacingPx: number) => spacingPx >= 24 ? 2 : spacingPx >= 8 ? 1 : 0;

/** Device size for a CSS viewport at a pixel ratio. */
export const deviceSize = (viewport: Viewport, dpr = 1) =>
	({ width: Math.max(1, Math.round(viewport.width * dpr)), height: Math.max(1, Math.round(viewport.height * dpr)) });

/**
 * Projects and accumulates every frame point into `state.accum`. Leaf
 * points use a larger kernel when their tile's average spacing on screen
 * is wide, aggregate samples when their cells are large.
 */
export function accumulate(state: SplatState, frame: Frame, camera: Camera, viewport: Viewport, dpr = 1) {
	const { width, height } = deviceSize(viewport, dpr);
	const channels = frame.channels;
	resize(state, width, height, channels);
	const p = projection(camera, viewport);
	const accum = state.accum;
	const flat = p.mode === "2d";
	const ex = p.eye.x, ey = p.eye.y, ez = p.eye.z;
	const rx = p.right.x, rz = p.right.z;
	const ux = p.up.x, uy = p.up.y, uz = p.up.z;
	const fx = p.forward.x, fy = p.forward.y, fz = p.forward.z;
	const cx = p.cx * dpr, cy = p.cy * dpr, near = p.near;
	const orthographic = p.scale * dpr, focal = p.focal * dpr;
	const { x, y, z, c0, c1, c2 } = frame;
	for (let s = 0; s < frame.sources.length; s++) {
		const source = frame.sources[s];
		let spacing: number;
		if (source.kind === "points") {
			const scale = scaleAt(p, { x: source.centerX, y: p.target.y, z: source.centerZ });
			spacing = source.edgeLy * Math.min(scale, p.focal) / Math.sqrt(Math.max(1, source.tile.count));
		} else {
			const { layer } = source;
			const center = { x: layer.originX + layer.width * layer.cellLy / 2, y: p.target.y, z: layer.originZ + layer.height * layer.cellLy / 2 };
			spacing = layer.cellLy * Math.min(scaleAt(p, center), p.focal) / 2;
		}
		const radius = Math.round(pointRadius(spacing) * dpr);
		const r2 = radius * radius;
		for (let i = frame.start[s], end = frame.end[s]; i < end; i++) {
			const dx = x[i] - ex, dy = y[i] - ey, dz = z[i] - ez;
			const vx = dx * rx + dz * rz;
			const vy = dx * ux + dy * uy + dz * uz;
			let sx: number, sy: number;
			if (flat) {
				sx = cx + vx * orthographic;
				sy = cy - vy * orthographic;
			} else {
				const depth = dx * fx + dy * fy + dz * fz;
				if (depth <= near) continue;
				const k = focal / depth;
				sx = cx + vx * k;
				sy = cy - vy * k;
			}
			const px = Math.floor(sx), py = Math.floor(sy);
			if (px < -radius || py < -radius || px >= width + radius || py >= height + radius) continue;
			const w0 = c0[i], w1 = c1[i], w2 = c2[i];
			if (radius === 0) {
				const o = (py * width + px) * channels;
				accum[o] += w0;
				if (channels > 1) accum[o + 1] += w1;
				if (channels > 2) accum[o + 2] += w2;
				continue;
			}
			for (let oy = -radius; oy <= radius; oy++) {
				const qy = py + oy;
				if (qy < 0 || qy >= height) continue;
				for (let ox = -radius; ox <= radius; ox++) {
					const qx = px + ox;
					if (qx < 0 || qx >= width || ox * ox + oy * oy > r2) continue;
					const o = (qy * width + qx) * channels;
					accum[o] += w0;
					if (channels > 1) accum[o + 1] += w1;
					if (channels > 2) accum[o + 2] += w2;
				}
			}
		}
	}
	return state;
}

const [bgR, bgG, bgB] = channelsOf(background);
const [unknownR, unknownG, unknownB] = channelsOf(unknownColor);

/** Tone-maps `state.accum` into `state.image` on a log scale relative to each channel's peak. */
export function toneMap(state: SplatState, mode: FrameMode) {
	const { accum, pixels, channels } = state;
	const count = state.width * state.height;
	let peak0 = 0, peak1 = 0;
	for (let i = 0; i < count; i++) {
		const o = i * channels;
		if (accum[o] > peak0) peak0 = accum[o];
		if (mode === "stale" && accum[o + 1] > peak1) peak1 = accum[o + 1];
	}
	const scale0 = peak0 > 0 ? 1 / Math.log1p(peak0) : 0;
	const scale1 = peak1 > 0 ? 1 / Math.log1p(peak1) : 0;
	for (let i = 0; i < count; i++) {
		const o = i * channels;
		const v0 = accum[o];
		if (mode === "density") {
			pixels[i] = v0 > 0 ? densityTable[1 + Math.floor(254 * Math.min(1, Math.log1p(v0) * scale0))] : backgroundPixel;
		} else if (mode === "stale") {
			const v1 = accum[o + 1];
			pixels[i] = v0 > 0 ? staleTable[1 + Math.floor(254 * Math.min(1, Math.log1p(v0) * scale0))]
				: v1 > 0 ? dimTable[1 + Math.floor(254 * Math.min(1, Math.log1p(v1) * scale1))] : backgroundPixel;
		} else {
			if (!(v0 > 0)) {
				pixels[i] = backgroundPixel;
				continue;
			}
			const known = accum[o + 1];
			const alpha = 0.35 + 0.65 * Math.min(1, Math.log1p(v0) * scale0);
			let r = unknownR, g = unknownG, b = unknownB;
			if (known > 0) {
				const color = ageTable[Math.max(0, Math.min(255, Math.round(255 * accum[o + 2] / known)))];
				r = color & 0xff;
				g = color >> 8 & 0xff;
				b = color >> 16 & 0xff;
			}
			pixels[i] = pack(
				Math.round(bgR + (r - bgR) * alpha), Math.round(bgG + (g - bgG) * alpha), Math.round(bgB + (b - bgB) * alpha));
		}
	}
	return state;
}

/** Accumulates and tone-maps a frame; `state.image` is ready for `new ImageData(state.image, width, height)`. */
export function renderFrame(state: SplatState, frame: Frame, camera: Camera, viewport: Viewport, dpr = 1) {
	return toneMap(accumulate(state, frame, camera, viewport, dpr), frame.mode);
}

// Picking.

export interface PickedSystem {
	key: string;
	/** Record index in the leaf tile. */
	index: number;
	address: string;
	position: Vec3;
	/** Screen distance in CSS pixels. */
	distancePx: number;
}

/** Nearest drawn leaf system within `radius` CSS pixels; ties go to the nearer depth, then the lower address. */
export function pickSystem(frame: Frame, camera: Camera, viewport: Viewport, pixel: ScreenPoint, radius = 10): PickedSystem | undefined {
	const p = projection(camera, viewport);
	let best: { s: number; i: number; distance: number; depth: number } | undefined;
	for (let s = 0; s < frame.sources.length; s++) {
		const source = frame.sources[s];
		if (source.kind !== "points") continue;
		for (let i = frame.start[s], end = frame.end[s]; i < end; i++) {
			const dx = frame.x[i] - p.eye.x, dy = frame.y[i] - p.eye.y, dz = frame.z[i] - p.eye.z;
			const depth = dx * p.forward.x + dy * p.forward.y + dz * p.forward.z;
			let sx: number, sy: number;
			const vx = dx * p.right.x + dz * p.right.z;
			const vy = dx * p.up.x + dy * p.up.y + dz * p.up.z;
			if (p.mode === "2d") {
				sx = p.cx + vx * p.scale;
				sy = p.cy - vy * p.scale;
			} else {
				if (depth <= p.near) continue;
				sx = p.cx + vx * p.focal / depth;
				sy = p.cy - vy * p.focal / depth;
			}
			const distance = Math.hypot(sx - pixel.x, sy - pixel.y);
			if (distance > radius) continue;
			if (best) {
				const other = (frame.sources[best.s] as Extract<FrameSource, { kind: "points" }>).tile.addresses[frame.record[best.i]];
				const mine = source.tile.addresses[frame.record[i]];
				if (distance > best.distance || (distance === best.distance && (depth > best.depth || (depth === best.depth && mine >= other)))) continue;
			}
			best = { s, i, distance, depth };
		}
	}
	if (!best) return;
	const source = frame.sources[best.s] as Extract<FrameSource, { kind: "points" }>;
	const index = frame.record[best.i];
	return {
		key: source.key, index, address: source.tile.addresses[index].toString(),
		position: { x: frame.x[best.i], y: frame.y[best.i], z: frame.z[best.i] }, distancePx: best.distance,
	};
}

export interface PickedCell {
	key: string;
	/** Record index in the cell layer. */
	index: number;
	/** Cell center at its mean Y; fly here to inspect the cell. */
	center: Vec3;
	sizeLy: number;
	systems: number;
}

/**
 * Drawn aggregate cell under a pixel, found on the plane `Y = target.y`.
 * The finest drawn layer wins; cells in hidden quadrants are skipped.
 */
export function pickCell(frame: Frame, camera: Camera, viewport: Viewport, pixel: ScreenPoint): PickedCell | undefined {
	const point = unproject(projection(camera, viewport), pixel);
	if (!point) return;
	let best: PickedCell | undefined;
	for (const source of frame.sources) {
		if (source.kind !== "cells") continue;
		const { layer } = source;
		const index = cellAt(layer, point.x, point.z);
		if (index < 0 || source.hidden & 1 << cellQuadrant(layer, index)) continue;
		if (best && best.sizeLy <= layer.cellLy) continue;
		best = { key: source.key, index, center: cellCenter(layer, index), sizeLy: layer.cellLy, systems: layer.systems[index] };
	}
	return best;
}
