// CPU renderer ("Renderer"): a continuous density cloud with resolved
// systems drawn over it as stars. Every drawn item, a leaf system or an
// aggregate cell, is splatted with a footprint that matches the screen area
// it stands for, so neighboring levels of detail show the same surface
// brightness. Pure functions over caller-owned buffers; hot loops allocate
// nothing.
import { drawFadeFrom, projection, unproject, type Camera, type ScreenPoint, type Vec3, type Viewport } from "./camera";
import { ageValue, cellAt, cellCenter, cellQuadrant, layerFromAggregate, staleCount, unknownCount, type AgeThreshold, type CellLayer } from "./layers";
import type { DrawTile } from "./select";
import { dayMs, tileEdge, unknownDay, type LeafTile, type Manifest } from "./tile-format";
import type { Layer } from "./url-state";

export type FrameSource =
	| { kind: "cells"; key: string; layer: CellLayer; hidden: number }
	| { kind: "points"; key: string; tile: LeafTile; edgeLy: number; centerX: number; centerZ: number; dayEpochMs: number; edgeDays: readonly number[] };

/**
 * What the map shows. `realistic`: systems as stars on a dark ground, with
 * a faint haze where they are too many to tell apart. In the others
 * brightness is the density of systems and the hue is a reading of it:
 * `density`: one hue. `age`: how long ago systems were last seen.
 * `stale`: the share of systems older than the threshold.
 */
export type FrameMode = "realistic" | "density" | "age" | "stale";
/** Modes that draw one channel: the number of systems. */
const plain = (mode: FrameMode) => mode === "density" || mode === "realistic";
export interface FrameStyle {
	layer: Layer;
	threshold: AgeThreshold | null;
	/** Aggregate heights are clamped to this range (the manifest's). */
	yRange?: { min: number; max: number };
}

/** A threshold selects the stale share whatever the layer; without one the layer decides. */
export const frameMode = ({ layer, threshold }: Pick<FrameStyle, "layer" | "threshold">): FrameMode =>
	threshold ? "stale" : layer === "age" ? "age" : layer === "density" ? "density" : "realistic";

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
 * World items with their weights: one per leaf system and one per visible
 * aggregate cell, at the cell's center and mean height. Channels are
 * density `[systems]`, age `[systems, known, known × age]` and stale
 * `[systems, known, stale]`.
 */
export interface Frame {
	mode: FrameMode;
	channels: number;
	count: number;
	/** How many of the items are aggregate cells. */
	cells: number;
	x: Float32Array;
	y: Float32Array;
	z: Float32Array;
	/** Edge in light years of the item's cell: an aggregate cell, or a leaf system's cell of the leaf's crowding grid. */
	size: Float32Array;
	/** Systems in that cell, and the standard deviation of their heights. */
	crowd: Float32Array;
	spread: Float32Array;

	c0: Float32Array;
	c1: Float32Array;
	c2: Float32Array;
	/** Leaf record or cell record index of each item. */
	record: Int32Array;
	sources: FrameSource[];
	/** Item range `[start[s], end[s])` of source `s`. */
	start: Int32Array;
	end: Int32Array;
	/** Per-source seed for the positions of stars drawn inside sparse cells. */
	seeds: Uint32Array;
	minY: number;
	maxY: number;
}

export function createFrame(): Frame {
	return {
		mode: "density", channels: 1, count: 0, cells: 0, sources: [], minY: -Infinity, maxY: Infinity,
		x: new Float32Array(0), y: new Float32Array(0), z: new Float32Array(0), spread: new Float32Array(0), size: new Float32Array(0), crowd: new Float32Array(0),
		c0: new Float32Array(0), c1: new Float32Array(0), c2: new Float32Array(0),
		record: new Int32Array(0), start: new Int32Array(0), end: new Int32Array(0), seeds: new Uint32Array(0),
	};
}

function grow(frame: Frame, capacity: number) {
	if (frame.x.length >= capacity) return;
	const size = Math.max(capacity, frame.x.length * 2, 1024);
	frame.x = new Float32Array(size);
	frame.y = new Float32Array(size);
	frame.z = new Float32Array(size);
	frame.spread = new Float32Array(size);
	frame.size = new Float32Array(size);
	frame.crowd = new Float32Array(size);
	frame.c0 = new Float32Array(size);
	frame.c1 = new Float32Array(size);
	frame.c2 = new Float32Array(size);
	frame.record = new Int32Array(size);
}

/** FNV-1a of a string, for per-source seeds. */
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

/** Cells per side of the grid that measures how crowded each part of a leaf is; a cell matches one cell of the leaf's parent. */
export const leafGrid = 32;
const leafCrowds = new WeakMap<LeafTile, { count: Float32Array; spread: Float32Array }>();
const cellCrowds = new WeakMap<CellLayer, Float32Array>();

/** Mean of a grid over each cell's 3 × 3 neighborhood, counting only cells inside the grid. */
function smoothGrid(values: Float32Array | Float64Array, width: number, height: number) {
	const out = new Float32Array(values.length);
	for (let cz = 0; cz < height; cz++) for (let cx = 0; cx < width; cx++) {
		let sum = 0, cells = 0;
		for (let dz = -1; dz <= 1; dz++) {
			const z = cz + dz;
			if (z < 0 || z >= height) continue;
			for (let dx = -1; dx <= 1; dx++) {
				const x = cx + dx;
				if (x < 0 || x >= width) continue;
				sum += values[z * width + x];
				cells++;
			}
		}
		out[cz * width + cx] = sum / cells;
	}
	return out;
}

/**
 * Systems per cell around each record of a cell layer: the mean over the
 * cell's 3 × 3 neighborhood, so the chance counts of single cells do not
 * show as a patchwork where the cloud gives way to stars.
 */
export function cellCrowding(layer: CellLayer) {
	let crowd = cellCrowds.get(layer);
	if (crowd) return crowd;
	const grid = new Float64Array(layer.width * layer.height);
	for (let i = 0; i < layer.count; i++) grid[layer.cellZ[i] * layer.width + layer.cellX[i]] = layer.systems[i];
	const smoothed = smoothGrid(grid, layer.width, layer.height);
	crowd = new Float32Array(layer.count);
	for (let i = 0; i < layer.count; i++) crowd[i] = smoothed[layer.cellZ[i] * layer.width + layer.cellX[i]];
	cellCrowds.set(layer, crowd);
	return crowd;
}

/**
 * For each leaf system, the systems per cell around it in a 32 × 32 grid
 * over the tile (smoothed like `cellCrowding` and interpolated between
 * cell centers) and the deviation of the heights in the same 3 × 3
 * neighborhood. An aggregate cell carries the same two numbers, so both
 * kinds of tile resolve into stars at the same density on screen.
 */
export function leafCrowding(tile: LeafTile, edgeLy: number, centerX: number, centerZ: number) {
	let crowd = leafCrowds.get(tile);
	if (crowd) return crowd;
	const cells = leafGrid * leafGrid;
	const counts = new Float32Array(cells), sums = new Float64Array(cells), squares = new Float64Array(cells);
	const scale = leafGrid / edgeLy, minX = centerX - edgeLy / 2, minZ = centerZ - edgeLy / 2;
	const clampCell = (value: number) => Math.max(0, Math.min(leafGrid - 1, value));
	for (let i = 0; i < tile.count; i++) {
		const c = clampCell(Math.floor((tile.positions[3 * i + 2] - minZ) * scale)) * leafGrid + clampCell(Math.floor((tile.positions[3 * i] - minX) * scale));
		const height = tile.positions[3 * i + 1];
		counts[c]++;
		sums[c] += height;
		squares[c] += height * height;
	}
	const smoothed = smoothGrid(counts, leafGrid, leafGrid);
	// Means over the same neighborhoods, so the common divisor cancels in the deviation.
	const heights = smoothGrid(sums, leafGrid, leafGrid), squared = smoothGrid(squares, leafGrid, leafGrid);
	crowd = { count: new Float32Array(tile.count), spread: new Float32Array(tile.count) };
	for (let i = 0; i < tile.count; i++) {
		const u = (tile.positions[3 * i] - minX) * scale - 0.5, v = (tile.positions[3 * i + 2] - minZ) * scale - 0.5;
		const x0 = clampCell(Math.floor(u)), z0 = clampCell(Math.floor(v));
		const x1 = clampCell(x0 + 1), z1 = clampCell(z0 + 1);
		const fu = Math.max(0, Math.min(1, u - x0)), fv = Math.max(0, Math.min(1, v - z0));
		crowd.count[i] = Math.max(1 / 9, (smoothed[z0 * leafGrid + x0] * (1 - fu) + smoothed[z0 * leafGrid + x1] * fu) * (1 - fv)
			+ (smoothed[z1 * leafGrid + x0] * (1 - fu) + smoothed[z1 * leafGrid + x1] * fu) * fv);
		const c = clampCell(Math.floor(v + 0.5)) * leafGrid + clampCell(Math.floor(u + 0.5));
		const mean = heights[c] / smoothed[c];
		crowd.spread[i] = Math.sqrt(Math.max(0, squared[c] / smoothed[c] - mean * mean));
	}
	leafCrowds.set(tile, crowd);
	return crowd;
}

/** Fills `frame` from sources. Cells in hidden quadrants are skipped. */
export function buildFrame(frame: Frame, sources: readonly FrameSource[], style: FrameStyle): Frame {
	const mode = frameMode(style);
	const threshold = style.threshold;
	let total = 0;
	for (const source of sources) {
		if (source.kind === "points") total += source.tile.count;
		else if (!source.hidden) total += source.layer.count;
		else for (let i = 0; i < source.layer.count; i++) if (!(source.hidden & 1 << cellQuadrant(source.layer, i))) total++;
	}
	grow(frame, total);
	if (frame.start.length < sources.length) {
		frame.start = new Int32Array(sources.length);
		frame.end = new Int32Array(sources.length);
		frame.seeds = new Uint32Array(sources.length);
	}
	const { x, y, z, spread, size: sizes, crowd, c0, c1, c2, record } = frame;
	let n = 0, cellItems = 0;
	sources.forEach((source, s) => {
		frame.start[s] = n;
		frame.seeds[s] = hashKey(source.key);
		if (source.kind === "points") {
			const { tile, dayEpochMs, edgeDays } = source;
			const edgeDay = threshold ? Math.ceil((threshold.edgeMs - dayEpochMs) / dayMs) : 0;
			const buckets = edgeDays.length;
			const positions = tile.positions, days = tile.seenDays;
			const crowding = leafCrowding(tile, source.edgeLy, source.centerX, source.centerZ);
			const cellLy = source.edgeLy / leafGrid;
			for (let i = 0; i < tile.count; i++, n++) {
				sizes[n] = cellLy;
				crowd[n] = crowding.count[i];
				spread[n] = crowding.spread[i];
				x[n] = positions[3 * i];
				y[n] = positions[3 * i + 1];
				z[n] = positions[3 * i + 2];
				record[n] = i;
				c0[n] = 1;
				if (plain(mode)) continue;
				const day = days[i];
				if (day === unknownDay) c1[n] = c2[n] = 0;
				else if (mode === "stale") {
					c1[n] = 1;
					c2[n] = day < edgeDay ? 1 : 0;
				} else {
					let bucket = 0;
					while (bucket < buckets && day < edgeDays[bucket]) bucket++;
					c1[n] = 1;
					c2[n] = bucket / buckets;
				}
			}
		} else {
			const { layer, hidden } = source;
			const size = layer.cellLy;
			const crowding = cellCrowding(layer);
			for (let i = 0; i < layer.count; i++) {
				if (hidden && hidden & 1 << cellQuadrant(layer, i)) continue;
				const systems = layer.systems[i];
				x[n] = layer.originX + (layer.cellX[i] + 0.5) * size;
				y[n] = layer.meanY[i];
				z[n] = layer.originZ + (layer.cellZ[i] + 0.5) * size;
				spread[n] = layer.stdY[i];
				sizes[n] = size;
				crowd[n] = crowding[i];
				record[n] = i;
				c0[n] = systems;
				if (!plain(mode)) {
					const known = systems - unknownCount(layer, i);
					c1[n] = known;
					c2[n] = known > 0 ? mode === "stale" ? staleCount(layer, i, threshold!) : known * ageValue(layer, i) : 0;
				}
				n++;
			}
		}
		frame.end[s] = n;
		if (source.kind === "cells") cellItems += n - frame.start[s];
	});
	frame.cells = cellItems;
	frame.mode = mode;
	frame.channels = plain(mode) ? 1 : 3;
	frame.count = n;
	frame.sources = [...sources];
	frame.minY = style.yRange?.min ?? -Infinity;
	frame.maxY = style.yRange?.max ?? Infinity;
	return frame;
}

// Colors.

export const background = "#0c1622";
/** Ground of the realistic view, and its haze from thin to dense: warm grays, never bright. */
export const nightColor = "#07090d";
export const hazeStops = ["#1b1714", "#3a2f27", "#5c4a3c", "#8a7260", "#b9a48f"];
/** Opacity of the densest haze. */
export const hazeOpacity = 0.6;
/**
 * A view of the whole galaxy looks through few known systems per square
 * light year, so its haze is lifted: between these distances from the eye
 * to the target, in light years, the haze comes to count each system
 * `hazeGlow[0]` times and to be `hazeGlow[1]` times as opaque.
 */
export const hazeGlowRange = [3000, 40_000] as const;
export const hazeGlow = [8, 1.4] as const;
/** How far the haze of a view at this distance is lifted, 0 to 1; even steps per doubling. */
export const hazeLift = (distance: number) => smooth(Math.log(distance / hazeGlowRange[0]) / Math.log(hazeGlowRange[1] / hazeGlowRange[0]));
/** CSS pixels per pixel of the haze, each way. */
export const hazeCoarsen = 2;
/** One hue for density, dark to light. Wider in lightness than the galaxy page's ramp, so dense regions stand out of the cloud. */
export const densityStops = ["#113a38", "#1a6452", "#2a9577", "#3fd3a8", "#8df3d6"];
/** Sequential ramp for both age readings, newest or none (violet) to oldest or all (yellow); lightness rises along it. */
export const ageStops = ["#4b3a9e", "#8a3fa6", "#c9477a", "#f07a4a", "#fbd46d"];
export const unknownColor = "#6b7785";
/** A resolved system in the density reading: lighter than the top of the ramp, so points read as points. */
export const starColor = "#ffffff";
/** A resolved system known to be populated, in the density reading. */
export const populatedColor = "#ffb454";

const channelsOf = (hex: string) => [1, 3, 5].map(offset => parseInt(hex.slice(offset, offset + 2), 16));
const pack = (r: number, g: number, b: number) => (r | g << 8 | b << 16 | 0xff << 24) >>> 0;
const [bgR, bgG, bgB] = channelsOf(background);
const [unknownR, unknownG, unknownB] = channelsOf(unknownColor);
const smooth = (t: number) => t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t);

/** 256-entry packed RGBA ramp. */
export function lookupTable(stops: readonly string[]) {
	const table = new Uint32Array(256);
	const colors = stops.map(channelsOf);
	for (let i = 0; i < 256; i++) {
		const position = i / 255 * (colors.length - 1);
		const left = Math.min(Math.floor(position), colors.length - 2);
		const mix = position - left;
		const [r, g, b] = [0, 1, 2].map(c => Math.round(colors[left][c] + mix * (colors[left + 1][c] - colors[left][c])));
		table[i] = pack(r, g, b);
	}
	return table;
}

/** Exponent applied to the logarithmic tone: above 1 it spends more of the ramp on the denser half of the range. */
export const toneGamma = 1.5;
/** Ramp position of tone `t ∈ [0, 1]`. */
export const tonePosition = (t: number) => t ** toneGamma;
/** Opacity of the cloud over the background at a ramp position: thin regions fade out instead of ending at an edge. */
export const cloudAlpha = (position: number) => smooth(position / 0.1);

const mixPixel = (color: number, alpha: number) => pack(
	Math.round(bgR + ((color & 0xff) - bgR) * alpha), Math.round(bgG + ((color >> 8 & 0xff) - bgG) * alpha),
	Math.round(bgB + ((color >> 16 & 0xff) - bgB) * alpha));

/** Density ramp color and cloud opacity by tone (0–255). */
export const rampTable = (() => {
	const ramp = lookupTable(densityStops);
	return new Uint32Array(256).map((_, i) => ramp[Math.round(255 * tonePosition(i / 255))]);
})();
export const cloudAlphas = new Float32Array(256).map((_, i) => cloudAlpha(tonePosition(i / 255)));
/** Density cloud color by tone (0–255), already faded into the background; entry 0 is the background. */
export const densityTable = new Uint32Array(256).map((_, i) => mixPixel(rampTable[i], cloudAlphas[i]));
/** Opacity of an age hue over the background by tone (0–255): brightness is density here too. */
export const hueAlpha = new Float32Array(256).map((_, i) => {
	const position = tonePosition(i / 255);
	return cloudAlpha(position) * (0.5 + 0.5 * position);
});
const [nightR, nightG, nightB] = channelsOf(nightColor);
export const nightPixel = pack(nightR, nightG, nightB);
/** Haze color and opacity by tone (0–255), and the haze already laid over the night ground. */
export const hazeRamp = (() => {
	const ramp = lookupTable(hazeStops);
	return new Uint32Array(256).map((_, i) => ramp[Math.round(255 * tonePosition(i / 255))]);
})();
export const hazeAlphas = new Float32Array(256).map((_, i) => hazeOpacity * smooth(tonePosition(i / 255) / 0.15));
const over = (color: number, alpha: number, r: number, g: number, b: number) => pack(
	Math.round(r + ((color & 0xff) - r) * alpha), Math.round(g + ((color >> 8 & 0xff) - g) * alpha), Math.round(b + ((color >> 16 & 0xff) - b) * alpha));
export const hazeTable = new Uint32Array(256).map((_, i) => over(hazeRamp[i], hazeAlphas[i], nightR, nightG, nightB));
export const ageTable = lookupTable(ageStops);
export const backgroundPixel = pack(bgR, bgG, bgB);
export const starPixel = pack(...channelsOf(starColor) as [number, number, number]);
export const populatedPixel = pack(...channelsOf(populatedColor) as [number, number, number]);
export const unknownPixel = pack(unknownR, unknownG, unknownB);

// Splatting.

/** Pyramid levels of the cloud: pixels of 1 to 64 cloud pixels. */
export const cloudLevels = 7;
const levelPixels = Array.from({ length: cloudLevels }, (_, level) => 2 ** level);
/** Spare pixels around every pyramid level, so footprints may straddle the edge. */
const pad = 2;
/**
 * Width in CSS pixels of the cloud's kernel. Every aggregate cell is drawn
 * at this one width whatever its level of detail, so the cloud is the same
 * on both sides of a boundary between coarse and fine tiles. Selection
 * refines until cells are no wider than this (`defaultBudgets.cellPx`);
 * wider cells are split into a lattice of samples that are not.
 */
export const cloudKernel = 4;
/** Most samples per side that a cell wider than the kernel is split into, in 2D and in 3D, where each is a column of samples. */
export const maxCellSplit = 8;
const maxColumnSplit = 2;
/**
 * Mean spacing between systems, in CSS pixels, over which they come out of
 * the cloud as stars: none below the first, every system above the second.
 */
export const starFade = [3, 10] as const;
/**
 * The cloud dims as its systems come out as stars, over a wider range of
 * spacings than `starFade` so the change is gradual, and never below
 * `cloudFloor` of its opacity: a backdrop that still shows where systems
 * are dense.
 */
export const cloudFade = [3, 20] as const;
export const cloudFloor = 0.06;
/**
 * Systems per square light year, across the line of sight, drawn at the top
 * of the ramp, and how many times thinner the cloud fades into the
 * background. The scale is fixed: a region keeps its brightness at every
 * zoom and wherever the view is pointed.
 */
export const brightDensity = 2;
/** The same for the realistic view's haze, which keeps its gradations where the density reading is long saturated. */
export const hazeBright = 8;
export const toneRange = 20_000;
/** Most samples of an aggregate cell's column of heights in 3D, and most stars drawn for a sparse cell. */
export const maxColumnSamples = 6;
/**
 * A frame of many aggregate cells draws shorter columns of samples: no more
 * than the second number once it holds the first number of cells. Each
 * sample is then wider, so a column is as tall and only less sharp. Such
 * frames are the ones still waiting for finer tiles, and they would
 * otherwise take several times as long to draw as the frames around them.
 */
export const columnLimits = [[12_000, 3], [32_000, 2]] as const;
export const maxCellStars = 8;

/** Deviations of height that a column's samples span. */
const columnSpan = 3.4;
// For 1–6 samples: evenly spaced heights across the span, in deviations, and the normal weight of each.
const columnOffsets = Array.from({ length: maxColumnSamples }, (_, n) =>
	Array.from({ length: n + 1 }, (_, j) => columnSpan * ((j + 0.5) / (n + 1) - 0.5)));
const columnWeights = columnOffsets.map(offsets => {
	const weights = offsets.map(t => Math.exp(-t * t / 2));
	const total = weights.reduce((sum, weight) => sum + weight, 0);
	return weights.map(weight => weight / total);
});

export interface SplatState {
	/** Device pixels. */
	width: number;
	height: number;
	/** Floats per cloud pixel: density and its resolved part, then in hue modes the dated weight and the hue weight. */
	channels: number;
	/** RGBA bytes for `ImageData`. */
	image: Uint8ClampedArray<ArrayBuffer>;
	/** The same bytes as packed little-endian RGBA. */
	pixels: Uint32Array;
	/** Device pixels per cloud pixel: the cloud is kept near CSS resolution. */
	cloudScale: number;
	cloudWidth: number;
	cloudHeight: number;
	/**
	 * Accumulation pyramid, `channels` interleaved floats per pixel. Level `i`
	 * has pixels of `2^i` cloud pixels and `pad` spare pixels on every side.
	 * After `collapse`, level 0 holds the cloud: systems per square light year
	 * across the line of sight.
	 */
	levels: Float32Array[];
	levelWidth: Int32Array;
	levelHeight: Int32Array;
	/** Highest level written this frame, or −1. */
	top: number;
	/** Opacity of the whole cloud this frame: below 1 where a 3D view is close to its target (`closeness`). */
	cloudOpacity: number;
	/** How far the realistic view's haze is lifted this frame (`hazeLift`); 0 in the other readings. */
	lift: number;
	/** Resolved systems of this frame: device x, y, opacity and radius, then a packed color. */
	stars: Float32Array;
	starColors: Uint32Array;
	starCount: number;
}

export function createSplatState(): SplatState {
	const image = new Uint8ClampedArray(new ArrayBuffer(0));
	return {
		width: 0, height: 0, channels: 2, image, pixels: new Uint32Array(image.buffer), cloudScale: 1, cloudWidth: 0, cloudHeight: 0,
		levels: [], levelWidth: new Int32Array(cloudLevels), levelHeight: new Int32Array(cloudLevels), top: -1, cloudOpacity: 1, lift: 0,
		stars: new Float32Array(0), starColors: new Uint32Array(0), starCount: 0,
	};
}

function resize(state: SplatState, width: number, height: number, cloudScale: number, channels: number) {
	if (state.width !== width || state.height !== height) {
		state.image = new Uint8ClampedArray(new ArrayBuffer(width * height * 4));
		state.pixels = new Uint32Array(state.image.buffer);
	}
	const cloudWidth = Math.ceil(width / cloudScale), cloudHeight = Math.ceil(height / cloudScale);
	const same = state.cloudWidth === cloudWidth && state.cloudHeight === cloudHeight && state.channels === channels && state.levels.length === cloudLevels;
	for (let i = 0; i < cloudLevels; i++) {
		const w = Math.ceil(cloudWidth / 2 ** i) + 2 * pad, h = Math.ceil(cloudHeight / 2 ** i) + 2 * pad;
		if (same) {
			if (i <= state.top) state.levels[i].fill(0);
			continue;
		}
		state.levelWidth[i] = w;
		state.levelHeight[i] = h;
		state.levels[i] = new Float32Array(w * h * channels);
	}
	state.width = width;
	state.height = height;
	state.channels = channels;
	state.cloudScale = cloudScale;
	state.cloudWidth = cloudWidth;
	state.cloudHeight = cloudHeight;
	state.top = -1;
	state.starCount = 0;
}

/** Device size for a CSS viewport at a pixel ratio. */
export const deviceSize = (viewport: Viewport, dpr = 1) =>
	({ width: Math.max(1, Math.round(viewport.width * dpr)), height: Math.max(1, Math.round(viewport.height * dpr)) });

/** Share of a system drawn as a star at a mean spacing in CSS pixels. */
export const starShare = (spacingPx: number) => smooth((spacingPx - starFade[0]) / (starFade[1] - starFade[0]));
/** How far the cloud has dimmed toward `cloudFloor` at a mean spacing in CSS pixels; even steps per doubling of the spacing. */
export const cloudDim = (spacingPx: number) => smooth(Math.log(spacingPx / cloudFade[0]) / Math.log(cloudFade[1] / cloudFade[0]));
/** Star radius in CSS pixels: wider where systems are far apart on screen. */
export const starRadius = (spacingPx: number) => 1 + 1.2 * smooth((spacingPx - starFade[1]) / 24);
/** In 3D a star nearer than the view's target is drawn larger and a farther one smaller, within these factors. */
export const starDepthScale = [0.8, 2.5] as const;
/**
 * Distances from a 3D view's eye to its target, in light years, over which
 * the view changes from stars to the cloud: at the first and closer every
 * system in the draw range is a star and there is no cloud; at the second
 * and farther the cloud is whole and stars are only the systems that stand
 * apart on screen.
 */
export const closeRange = [80, 250] as const;
/** In 3D a star fainter than this opacity is not drawn. */
const faintStar = 0.04;
/** An item this far faded toward the draw range is not drawn. */
const faintFade = 0.005;
/** How far a 3D view at this distance from its target has turned from the cloud to stars; even steps per doubling. */
export const closeness = (distance: number) => 1 - smooth(Math.log(distance / closeRange[0]) / Math.log(closeRange[1] / closeRange[0]));
/** Share of an item drawn at a distance from the eye: 1 up to `drawFadeFrom` of the draw range, 0 at the range. */
export const rangeFade = (distance: number, far: number) => smooth((far - distance) / (far * (1 - drawFadeFrom)));

/**
 * Adds weights around level coordinates `(u, v)` with a quadratic B-spline
 * over 3 × 3 pixels; positions off the level are dropped. A lattice of
 * deposits no wider than a pixel sums to a flat field to within about 1%,
 * which a bilinear deposit does not: its ripple shows as a weave. One function
 * per channel count, so each stays specialized when the color mode changes.
 */
function deposit2(level: Float32Array, width: number, height: number, u: number, v: number, w0: number, w1: number) {
	const i = Math.round(u), j = Math.round(v);
	if (i < 1 || j < 1 || i + 1 >= width || j + 1 >= height) return;
	const fu = u - i, fv = v - j;
	const x0 = 0.5 * (0.5 - fu) * (0.5 - fu), x2 = 0.5 * (0.5 + fu) * (0.5 + fu), x1 = 1 - x0 - x2;
	const y0 = 0.5 * (0.5 - fv) * (0.5 - fv), y2 = 0.5 * (0.5 + fv) * (0.5 + fv), y1 = 1 - y0 - y2;
	const stride = 2 * width;
	let o = ((j - 1) * width + i - 1) * 2;
	for (let row = 0; row < 3; row++, o += stride) {
		const y = row === 0 ? y0 : row === 1 ? y1 : y2;
		const a = x0 * y, b = x1 * y, c = x2 * y;
		level[o] += w0 * a;
		level[o + 2] += w0 * b;
		level[o + 4] += w0 * c;
		if (w1 !== 0) {
			level[o + 1] += w1 * a;
			level[o + 3] += w1 * b;
			level[o + 5] += w1 * c;
		}
	}
}

function deposit4(level: Float32Array, width: number, height: number, u: number, v: number, w0: number, w1: number, w2: number, w3: number) {
	const i = Math.round(u), j = Math.round(v);
	if (i < 1 || j < 1 || i + 1 >= width || j + 1 >= height) return;
	const fu = u - i, fv = v - j;
	const x0 = 0.5 * (0.5 - fu) * (0.5 - fu), x2 = 0.5 * (0.5 + fu) * (0.5 + fu), x1 = 1 - x0 - x2;
	const y0 = 0.5 * (0.5 - fv) * (0.5 - fv), y2 = 0.5 * (0.5 + fv) * (0.5 + fv), y1 = 1 - y0 - y2;
	const stride = 4 * width;
	let o = ((j - 1) * width + i - 1) * 4;
	for (let row = 0; row < 3; row++, o += stride) {
		const y = row === 0 ? y0 : row === 1 ? y1 : y2;
		const a = x0 * y, b = x1 * y, c = x2 * y;
		level[o] += w0 * a;
		level[o + 2] += w2 * a;
		level[o + 3] += w3 * a;
		level[o + 4] += w0 * b;
		level[o + 6] += w2 * b;
		level[o + 7] += w3 * b;
		level[o + 8] += w0 * c;
		level[o + 10] += w2 * c;
		level[o + 11] += w3 * c;
		if (w1 !== 0) {
			level[o + 1] += w1 * a;
			level[o + 5] += w1 * b;
			level[o + 9] += w1 * c;
		}
	}
}

function pushStar(state: SplatState, x: number, y: number, opacity: number, radius: number, color: number) {
	if (x < -radius - 1 || y < -radius - 1 || x > state.width + radius + 1 || y > state.height + radius + 1) return;
	let n = state.starCount;
	if (n >= state.starColors.length) {
		const size = Math.max(32_768, n * 2);
		const stars = new Float32Array(size * 4);
		stars.set(state.stars.subarray(0, n * 4));
		const colors = new Uint32Array(size);
		colors.set(state.starColors.subarray(0, n));
		state.stars = stars;
		state.starColors = colors;
	}
	state.stars[4 * n] = x;
	state.stars[4 * n + 1] = y;
	state.stars[4 * n + 2] = opacity;
	state.stars[4 * n + 3] = radius;
	state.starColors[n] = color;
	state.starCount = n + 1;
}

/** Color of a resolved item: the star color for density, else its place on the age ramp, gray when unknown. */
const itemColor = (mode: FrameMode, known: number, value: number) =>
	plain(mode) ? starPixel : known > 0 ? ageTable[Math.max(0, Math.min(255, Math.round(255 * value / known)))] : unknownPixel;

/** Pyramid level whose pixels are the cloud's kernel at this many cloud pixels per CSS pixel. */
const kernelLevel = (cloudPerCss: number) => Math.max(0, Math.min(cloudLevels - 1, Math.ceil(Math.log2(cloudKernel * cloudPerCss) - 0.01)));

/**
 * Projects every frame item into the cloud pyramid and the star list.
 *
 * The cloud is a surface brightness: each system adds its weight times the
 * square of the pixels per light year at its depth, so a pixel holds
 * systems per square light year across the line of sight. That does not
 * change with zoom, and in 3D a distant region is as bright as a near one
 * of the same depth.
 *
 * Aggregate cells are drawn with one kernel (`cloudKernel`); cells wider
 * than it become a lattice of samples. A leaf system is drawn at the mean
 * spacing of the systems around it when that is wider. In 3D a cell is a
 * column of samples around its mean height, with a kernel wide enough to
 * close the gaps between them. Wider kernels go to coarser pyramid levels.
 *
 * Where systems are far enough apart to tell from one another (`starFade`)
 * they are also drawn as stars: a leaf system at its own position, a
 * sparse cell's systems at fixed pseudo-random positions inside the cell.
 * The second channel records how far the cloud under them has thinned
 * (`cloudDim`), and `toneMap` dims the cloud there.
 */
export function accumulate(state: SplatState, frame: Frame, camera: Camera, viewport: Viewport, dpr = 1) {
	const { width, height } = deviceSize(viewport, dpr);
	// The haze of the realistic view is smooth and faint, so it is kept at half the resolution of the other readings' cloud.
	const cloudScale = Math.max(1, Math.round(dpr)) * (frame.mode === "realistic" ? hazeCoarsen : 1);
	const channels = frame.channels + 1;
	resize(state, width, height, cloudScale, channels);
	const p = projection(camera, viewport);
	const flat = p.mode === "2d";
	const ex = p.eye.x, ey = p.eye.y, ez = p.eye.z;
	const rx = p.right.x, rz = p.right.z;
	const ux = p.up.x, uy = p.up.y, uz = p.up.z;
	const fx = p.forward.x, fy = p.forward.y, fz = p.forward.z;
	const cx = p.cx, cy = p.cy, near = p.near, focal = p.focal, orthographic = p.scale;
	// Cloud pixels per CSS pixel.
	const cs = dpr / cloudScale;
	const { levels, levelWidth, levelHeight } = state;
	const cloudWidth = state.cloudWidth, cloudHeight = state.cloudHeight;
	const last = cloudLevels - 1;
	const base = kernelLevel(cs), basePx = levelPixels[base];
	const hued = channels === 4;
	const { x, y, z, spread, size: sizes, crowd, c0, c1, c2, record, mode, minY, maxY } = frame;
	const far = p.far, fadeFrom = far * drawFadeFrom;
	// Close to its target a 3D view is every system in range as a star and no cloud; see `closeness`.
	const hazy = mode === "realistic";
	// The haze is a backdrop, so its columns are as short as a frame of many cells draws them.
	let columnSamples = mode === "realistic" ? columnLimits[columnLimits.length - 1][1] : maxColumnSamples;
	for (const [cells, samples] of columnLimits) if (frame.cells >= cells && samples < columnSamples) columnSamples = samples;
	const close = flat ? 0 : closeness(p.distance);
	const clouded = close < 1;
	state.cloudOpacity = 1 - close;
	state.lift = mode === "realistic" ? hazeLift(p.distance) : 0;
	// Screen height of a unit of world height, and of a unit of ground depth, relative to a unit across.
	const lift = Math.abs(uy), sink = flat ? 1 : Math.abs(fy);
	let top = -1;
	for (let s = 0; s < frame.sources.length; s++) {
		const source = frame.sources[s];
		const cells = source.kind === "cells";
		const populated = !cells && plain(mode) ? source.tile.systemFlags : undefined;
		const seed = frame.seeds[s];
		for (let i = frame.start[s], end = frame.end[s]; i < end; i++) {
			const dx = x[i] - ex, dy = y[i] - ey, dz = z[i] - ez;
			const vx = dx * rx + dz * rz;
			const vy = dx * ux + dy * uy + dz * uz;
			const depth = dx * fx + dy * fy + dz * fz;
			if (!flat && depth <= near) continue;
			const sizeLy = sizes[i];
			// Items fade out toward the draw range. A cell counts as a whole from its center, like the tiles that
			// replace it, so a coarse cell still waiting for them does not stand past the range as a wall of cloud.
			let fade = 1;
			if (!flat) {
				const from = Math.sqrt(dx * dx + dy * dy + dz * dz);
				if (from >= far) continue;
				if (from > fadeFrom) {
					fade = rangeFade(from, far);
					// Too faint to show, and weights this small would be subnormal sums, which are slow to add.
					if (fade < faintFade) continue;
				}
			}
			const k = flat ? orthographic : focal / depth;
			const kc = k * cs;
			// Cloud pixels across the item's cell, and up its column of heights.
			const footprint = sizeLy * kc;
			const column = flat ? 0 : spread[i] * kc * lift;
			const systems = c0[i];
			// Mean spacing on screen of the systems around the item, in CSS pixels. In a tilted view
			// the columns of the cells behind fill the height of this one, so only the cell's
			// foreshortened ground area counts.
			const spacing = sizeLy * k * Math.sqrt(sink / crowd[i]);
			const resolved = spacing <= starFade[0] ? 0 : spacing >= starFade[1] ? 1 : starShare(spacing);
			// Between stars and cloud a 3D view draws a share of its systems as whole stars, not all of them
			// faintly: fewer to draw, and the same ones every frame, so they come in one by one on the way in.
			const star = resolved >= close ? resolved * fade
				: close >= 1 || unit(seed ^ Math.imul(record[i] + 1, 0x9e3779b1)) < close ? fade : resolved * fade;
			const w1 = hued ? c1[i] : 0, w2 = hued ? c2[i] : 0;
			let size = basePx, split = 1, samples = 1;
			let lower = base, upperShare = 0, gain = kc * kc * fade;
			if (cells) {
				const most = flat ? maxCellSplit : maxColumnSplit;
				if (footprint > most * basePx) size = footprint / most;
				// A cell with few systems around it is spread over their spacing, like a leaf system: one system is not a dense cell.
				if (crowd[i] < 1 && footprint > size * Math.sqrt(crowd[i])) {
					size = footprint / Math.sqrt(crowd[i]);
					// Wider than the coarsest level: drawn narrower and dimmer, at the brightness of its true width.
					const over = Math.log2(size) - last;
					if (over > 0) gain *= 4 ** -over;
				}
				if (columnSpan * column > 2 * size) {
					// Half as many samples as kernels fit up the column, and a kernel wide enough to close the gaps between them.
					samples = Math.min(columnSamples, Math.ceil(columnSpan * column / (2 * size)));
					const gap = columnSpan * column / samples;
					if (gap > size) size = gap;
				}
				if (size > basePx) lower = Math.min(last, Math.ceil(Math.log2(size) - 0.1));
				const pixel = levelPixels[lower];
				// A cell spread wider than itself is one deposit: a lattice would only break it into spots.
				if (footprint > pixel && size < footprint) split = Math.min(most, footprint > 4 * pixel ? 8 : footprint > 2 * pixel ? 4 : 2);
			} else {
				// The spacing of the systems of the leaf's own cell, heights included, so they merge into a smooth column.
				const own = Math.sqrt(footprint * (footprint * sink + 2.6 * column) / crowd[i]);
				if (own > basePx) {
					const lambda = Math.log2(own);
					if (lambda >= last) {
						// Wider than the coarsest level: drawn narrower and dimmer, at the brightness of its true width.
						lower = last;
						gain *= 4 ** (last - lambda);
					} else {
						lower = Math.floor(lambda);
						upperShare = lambda - lower;
						if (upperShare < 0.04) upperShare = 0;
						else if (upperShare > 0.96) {
							lower++;
							upperShare = 0;
						}
					}
				}
			}
			const px = (cx + vx * k) * cs, py = (cy - vy * k) * cs;
			const reach = levelPixels[upperShare > 0 ? lower + 1 : lower] * 2 + (split > 1 ? footprint : 0);
			if (clouded && px >= -reach && px <= cloudWidth + reach && py >= -reach - 2 * column && py <= cloudHeight + reach + 2 * column) {
				// A deposit of weight w at a level adds w per level pixel; dividing by the pixel's area makes it a density.
				gain /= levelPixels[lower] * levelPixels[lower] * split * split;
				// The haze holds only the systems that are not stars: it does not dim under them, which would leave a
				// dark ring around a lone near star.
				const a0 = systems * gain * (hazy ? 1 - resolved : 1), a1 = !hazy && star > 0 ? a0 * cloudDim(spacing) : 0, a2 = w1 * gain, a3 = w2 * gain;
				if (split === 1 && samples === 1) {
					const scale = 1 / levelPixels[lower], weight = 1 - upperShare;
					const u = px * scale - 0.5 + pad, v = py * scale - 0.5 + pad;
					if (hued) deposit4(levels[lower], levelWidth[lower], levelHeight[lower], u, v, a0 * weight, a1 * weight, a2 * weight, a3 * weight);
					else deposit2(levels[lower], levelWidth[lower], levelHeight[lower], u, v, a0 * weight, a1 * weight);
					if (lower > top) top = lower;
					if (upperShare > 0) {
						// The coarser level's pixels have four times the area.
						const upper = lower + 1, coarse = 1 / levelPixels[upper], part = upperShare / 4;
						const cu = px * coarse - 0.5 + pad, cv = py * coarse - 0.5 + pad;
						if (hued) deposit4(levels[upper], levelWidth[upper], levelHeight[upper], cu, cv, a0 * part, a1 * part, a2 * part, a3 * part);
						else deposit2(levels[upper], levelWidth[upper], levelHeight[upper], cu, cv, a0 * part, a1 * part);
						if (upper > top) top = upper;
					}
				} else {
					// A lattice across the cell, each point a column of samples up the cell's heights,
					// straight up the screen.
					const offsets = columnOffsets[samples - 1], weights = columnWeights[samples - 1];
					const scale = 1 / levelPixels[lower], step = footprint / split, half = (split - 1) / 2;
					const level = levels[lower], lw = levelWidth[lower], lh = levelHeight[lower];
					for (let b = 0; b < split; b++) for (let a = 0; a < split; a++) {
						const qx = px + ((a - half) * rx + (b - half) * rz) * step, qy = py - ((a - half) * ux + (b - half) * uz) * step;
						const u = qx * scale - 0.5 + pad;
						for (let j = 0; j < samples; j++) {
							const weight = weights[j], v = (qy - offsets[j] * column) * scale - 0.5 + pad;
							if (hued) deposit4(level, lw, lh, u, v, a0 * weight, a1 * weight, a2 * weight, a3 * weight);
							else deposit2(level, lw, lh, u, v, a0 * weight, a1 * weight);
						}
					}
					if (lower > top) top = lower;
				}
			}
			if (star > (flat ? 0 : faintStar)) {
				const nearness = flat ? 1 : Math.sqrt(p.distance / depth);
				const radius = starRadius(spacing) * dpr * (nearness < starDepthScale[0] ? starDepthScale[0] : nearness > starDepthScale[1] ? starDepthScale[1] : nearness);
				const color = itemColor(mode, w1, w2);
				if (!cells) {
					pushStar(state, (cx + vx * k) * dpr, (cy - vy * k) * dpr, star, radius, populated && populated[record[i]] & 2 ? populatedPixel : color);
					continue;
				}
				// A cell wholly off screen has no stars to place.
				const around = footprint + 3 * column + 4;
				if (px < -around || px > cloudWidth + around || py < -around || py > cloudHeight + around) continue;
				const count = Math.min(maxCellStars, systems);
				const cellSeed = (seed ^ Math.imul(record[i] + 1, 0x9e3779b1)) >>> 0;
				const deviation = flat ? 0 : spread[i];
				for (let j = 0; j < count; j++) {
					const hash = Math.imul(cellSeed + j, 0x85ebca6b);
					const ox = (unit(hash + 1) - 0.5) * sizeLy, oz = (unit(hash + 2) - 0.5) * sizeLy;
					let oy = 0;
					if (deviation > 0) {
						const height = y[i] + (unit(hash + 3) + unit(hash + 4) + unit(hash + 5) - 1.5) * 2 * deviation;
						oy = (height < minY ? minY : height > maxY ? maxY : height) - y[i];
					}
					const sx = vx + ox * rx + oz * rz;
					const sy = vy + ox * ux + oy * uy + oz * uz;
					const starDepth = depth + ox * fx + oy * fy + oz * fz;
					if (!flat && starDepth <= near) continue;
					const sk = flat ? orthographic : focal / starDepth;
					pushStar(state, (cx + sx * sk) * dpr, (cy - sy * sk) * dpr, star, radius, color);
				}
			}
		}
	}
	state.top = top;
	return state;
}

/**
 * Adds each pyramid level into the next finer one with a 2× bilinear
 * upsample, ending with the whole cloud in level 0. Levels hold densities,
 * so values carry over unscaled.
 */
export function collapse(state: SplatState) {
	const { levels, levelWidth, levelHeight, channels } = state;
	for (let l = state.top; l > 0; l--) {
		const coarse = levels[l], fine = levels[l - 1];
		const cw = levelWidth[l], fw = levelWidth[l - 1], fh = levelHeight[l - 1];
		for (let n = 0; n < fh; n++) {
			// Fine row n lies between coarse rows j and j + 1, a quarter from the nearer one.
			const j = (n + 1) >> 1;
			const nearRow = n & 1 ? j : j + 1, farRow = n & 1 ? j + 1 : j;
			const rowNear = nearRow * cw * channels, rowFar = farRow * cw * channels;
			let o = n * fw * channels;
			for (let m = 0; m < fw; m++) {
				const i = (m + 1) >> 1;
				const nearColumn = (m & 1 ? i : i + 1) * channels, farColumn = (m & 1 ? i + 1 : i) * channels;
				for (let c = 0; c < channels; c++, o++) {
					// 9/16, 3/16, 3/16 and 1/16 of the four coarse pixels.
					fine[o] += 0.5625 * coarse[rowNear + nearColumn + c] + 0.1875 * (coarse[rowNear + farColumn + c] + coarse[rowFar + nearColumn + c])
						+ 0.0625 * coarse[rowFar + farColumn + c];
				}
			}
		}
	}
	return state;
}

/** Tone of a cloud density in systems per square light year: logarithmic over `toneRange`, 1 at `brightDensity`. */
export const toneOf = (density: number) => Math.min(1, Math.log1p(density * toneRange / brightDensity) / Math.log1p(toneRange));

/** Tone-maps the collapsed cloud into `state.image` and draws the stars over it. */
export function toneMap(state: SplatState, mode: FrameMode) {
	const { cloudWidth, cloudHeight, cloudScale, channels, width, height, pixels } = state;
	const cloud = state.levels[0], stride = state.levelWidth[0];
	const real = mode === "realistic";
	const lift = real ? state.lift : 0;
	const gain = toneRange / (real ? hazeBright / (1 + (hazeGlow[0] - 1) * lift) : brightDensity), scale = 255 / Math.log1p(toneRange);
	const lifted = 1 + (hazeGlow[1] - 1) * lift;
	const opacity = state.cloudOpacity;
	const empty = state.top < 0 || opacity <= 0;
	const fade = 1 - cloudFloor;
	const ground = real ? nightPixel : backgroundPixel;
	if (empty) {
		// No cloud this frame: the ground and the stars.
		pixels.fill(ground);
		drawStars(state);
		return state;
	}
	const whole = real ? hazeTable : densityTable, ramp = real ? hazeRamp : rampTable, alphas = real ? hazeAlphas : cloudAlphas;
	const groundR = real ? nightR : bgR, groundG = real ? nightG : bgG, groundB = real ? nightB : bgB;
	// The cloud row is tone-mapped once and repeated over `cloudScale` device rows.
	for (let cyRow = 0; cyRow < cloudHeight; cyRow++) {
		const row = cyRow * cloudScale * width;
		let o = ((cyRow + pad) * stride + pad) * channels;
		for (let cxColumn = 0; cxColumn < cloudWidth; cxColumn++, o += channels) {
			const density = cloud[o];
			let pixel = ground;
			if (density > 0) {
				const tone = Math.min(255, Math.log1p(density * gain) * scale) | 0;
				const resolved = cloud[o + 1];
				// The cloud dims toward `cloudFloor` where the systems under the pixel are drawn as stars.
				const dim = (resolved > 0 ? 1 - fade * Math.min(1, resolved / density) : 1) * opacity;
				if (channels === 2) {
					if (dim === 1 && lift === 0) pixel = whole[tone];
					else if (tone > 0) pixel = over(ramp[tone], Math.min(1, alphas[tone] * dim * lifted), groundR, groundG, groundB);
				} else if (tone > 0) {
					const known = cloud[o + 2];
					let r = unknownR, g = unknownG, b = unknownB;
					if (known > 0) {
						const color = ageTable[Math.max(0, Math.min(255, Math.round(255 * cloud[o + 3] / known)))];
						const share = Math.min(1, known / density);
						r += ((color & 0xff) - r) * share;
						g += ((color >> 8 & 0xff) - g) * share;
						b += ((color >> 16 & 0xff) - b) * share;
					}
					const alpha = hueAlpha[tone] * dim;
					pixel = pack(Math.round(bgR + (r - bgR) * alpha), Math.round(bgG + (g - bgG) * alpha), Math.round(bgB + (b - bgB) * alpha));
				}
			}
			const from = row + cxColumn * cloudScale, to = Math.min(from + cloudScale, row + width);
			for (let d = from; d < to; d++) pixels[d] = pixel;
		}
		for (let repeat = 1; repeat < cloudScale && cyRow * cloudScale + repeat < height; repeat++) pixels.copyWithin(row + repeat * width, row, row + width);
	}
	drawStars(state);
	return state;
}

/** Blends each star over the image as a soft disc, in list order. */
function drawStars(state: SplatState) {
	const { stars, starColors, width, height, image } = state;
	for (let n = 0; n < state.starCount; n++) {
		const sx = stars[4 * n], sy = stars[4 * n + 1], opacity = stars[4 * n + 2];
		const reach = stars[4 * n + 3] + 0.5, inverse = 1 / (reach * reach);
		const color = starColors[n];
		const r = color & 0xff, g = color >> 8 & 0xff, b = color >> 16 & 0xff;
		const x0 = Math.max(0, Math.floor(sx - reach)), x1 = Math.min(width - 1, Math.floor(sx + reach));
		const y0 = Math.max(0, Math.floor(sy - reach)), y1 = Math.min(height - 1, Math.floor(sy + reach));
		for (let py = y0; py <= y1; py++) {
			const dy = py + 0.5 - sy;
			for (let px = x0; px <= x1; px++) {
				const dx = px + 0.5 - sx;
				const falloff = 1 - (dx * dx + dy * dy) * inverse;
				if (falloff <= 0) continue;
				const alpha = opacity * falloff * falloff;
				const o = (py * width + px) * 4;
				image[o] += (r - image[o]) * alpha;
				image[o + 1] += (g - image[o + 1]) * alpha;
				image[o + 2] += (b - image[o + 2]) * alpha;
			}
		}
	}
}

/** Renders a frame; `state.image` is ready for `new ImageData(state.image, width, height)`. */
export function renderFrame(state: SplatState, frame: Frame, camera: Camera, viewport: Viewport, dpr = 1) {
	accumulate(state, frame, camera, viewport, dpr);
	collapse(state);
	return toneMap(state, frame.mode);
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
			// Past the draw range a system is not drawn, so it cannot be picked.
			if (dx * dx + dy * dy + dz * dz >= p.far * p.far) continue;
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
