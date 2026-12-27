/**
 * Draws a `Scene` with WebGL2. It keeps nothing between pictures but buffers, so each
 * one only depends on its arguments.
 *
 * Light adds up in a floating-point picture. What is bright there bleeds into its
 * surroundings, and the result goes on the canvas, which can be see-through to let
 * the galaxy map show behind it.
 */
import type { Viewport } from "../explorer/camera";
import { cross, length, times, type Lens, type OrreryCamera, type Triple } from "./camera";
import { earthHeight, earthMap, earthWidth } from "./earth";
import { radiusKm } from "./layout";
import { mostTowns } from "./lights";
import { lightOf, ringColors, speckOf, starLook, surface, type Color, type Look } from "./looks";
import { giantStrip, ringStrip, stripLength } from "./profiles";
import type { Scene, Spots } from "./scene";
import {
	beltFragment, beltRocks, beltVertex, bodyFragments, bodyVertex, downFragment, drawnBy, farStarVertex, finalFragment, glowFragment, glowVertex, gridFragment, hazeFragment, mostStorms,
	orbitFragment, orbitSegments, orbitVertex, pointFragment, ringFragment, ringSegments, ringVertex, screenVertex, skyFragment, skyVertex, stalkFragment, stalkVertex, upFragment,
} from "./shaders";
import { kmPerAu, lightSecondsPerAu, orbitOf } from "./system";

export type Picture = {
	scene: Scene;
	camera: OrreryCamera;
	view: Lens;
	viewport: Viewport;
	ratio: number;
	time: number;
	/** From 0 for see-through to 1 for a dark sky. */
	backdrop: number;
	/** Of the stars, and of everything else. */
	star: number;
	detail: number;
	/** The part of the usual size that stars and their light have at least. */
	grown: number;
	/** How strong its lines are, or 0 for none. */
	grid: number;
	/** Whether the grid has a size, which it only does at true scale. */
	measured: boolean;
	stalks: boolean;
	/** The height of the plane of the grid and stalks over the middle of the view. */
	plane: number;
	selected: number;
	hovered: number;
	/** How far along the way to the flat map, where all light comes from the side of the star and rings show the same tilt. */
	flat: { share: number; spots?: Spots };
	/** Draws this share of the pixels both ways, or all of them. */
	sharp?: number;
	/** Leaves out the bodies that another program draws. */
	only?: number;
};

/** At most this many pixels are computed. A larger canvas gets a coarser picture. */
const mostPixels = 5_200_000;
const bloomLevels = 6;
const farStars = 2_600;
const hazeSize = 384;
const orbitFloats = 17;
const stalkFloats = 7;
const amber: Color = [1, 0.5, 0.13];
const pale: Color = [1, 0.78, 0.5];
const steel: Color = [0.42, 0.6, 0.72];

/** The size of a cell of the grid in light-seconds: a power of ten that is a good part of the view. */
export function gridCell(distance: number) {
	const ls = distance * lightSecondsPerAu;
	const power = Math.log10(ls * 0.55);
	return { ls: 10 ** Math.floor(power), fine: 1 - (power - Math.floor(power)) };
}

export const drawnPixels = ({ width, height }: Viewport, ratio: number, sharp = 1) => {
	const by = Math.min(ratio, Math.sqrt(mostPixels / Math.max(1, width * height))) * sharp;
	return { width: Math.max(1, Math.round(width * by)), height: Math.max(1, Math.round(height * by)), ratio: by };
};

/** Milliseconds after which the orrery opens even if the graphics card never says that it is ready. */
export const longestPreparation = 2_000;
/** Milliseconds between two looks at whether a picture is there after which nobody knows when it was. */
const longestLook = 50;

type Program = { use: () => void; at: (name: string) => WebGLUniformLocation | null };
type Target = { texture: WebGLTexture; frame: WebGLFramebuffer; width: number; height: number };

/** As the shader numbers what volcanoes bring up. */
const ways = { scars: 0, lava: 1, vents: 2, flow: 3, frost: 4 } as const;

/** Undefined if the browser can't do it. */
export function createRenderer(canvas: HTMLCanvasElement) {
	const gl = canvas.getContext("webgl2", { alpha: true, premultipliedAlpha: true, antialias: false, depth: false, stencil: false, powerPreference: "high-performance" });
	if (!gl || !gl.getExtension("EXT_color_buffer_float") && !gl.getExtension("EXT_color_buffer_half_float")) return undefined;
	const programs: WebGLProgram[] = [], buffers: WebGLBuffer[] = [], arrays: WebGLVertexArrayObject[] = [], targets: Target[] = [], textures: WebGLTexture[] = [];

	const link = (vertex: string, fragment: string): Program => {
		const program = gl.createProgram()!;
		programs.push(program);
		for (const [kind, source] of [[gl.VERTEX_SHADER, vertex], [gl.FRAGMENT_SHADER, fragment]] as const) {
			const shader = gl.createShader(kind)!;
			gl.shaderSource(shader, source);
			gl.compileShader(shader);
			gl.attachShader(program, shader);
			gl.deleteShader(shader);
		}
		gl.linkProgram(program);
		const places = new Map<string, WebGLUniformLocation | null>();
		return {
			use: () => gl.useProgram(program),
			at: name => {
				if (!places.has(name)) places.set(name, gl.getUniformLocation(program, name));
				return places.get(name)!;
			},
		};
	};
	/** Many browsers complete programs next to everything else, as long as nobody asks how they turned out. */
	const parallel = gl.getExtension("KHR_parallel_shader_compile");
	const check = () => {
		for (const program of programs) {
			if (gl.getProgramParameter(program, gl.LINK_STATUS)) continue;
			const logs = gl.getAttachedShaders(program)?.map(shader => gl.getShaderInfoLog(shader));
			throw new Error(`Orrery shader: ${logs?.join(" ")} ${gl.getProgramInfoLog(program)}`);
		}
	};
	let checked: boolean | undefined;
	const right = () => {
		if (checked === undefined) {
			try {
				check();
				checked = true;
			} catch (error) {
				console.warn(error);
				checked = false;
			}
		}
		return checked;
	};
	const texture = (kind: number, wrap: number) => {
		const made = gl.createTexture()!;
		textures.push(made);
		gl.bindTexture(kind, made);
		gl.texParameteri(kind, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
		gl.texParameteri(kind, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
		gl.texParameteri(kind, gl.TEXTURE_WRAP_S, wrap);
		gl.texParameteri(kind, gl.TEXTURE_WRAP_T, wrap);
		return made;
	};
	const target = (): Target => {
		const made = { texture: texture(gl.TEXTURE_2D, gl.CLAMP_TO_EDGE), frame: gl.createFramebuffer()!, width: 0, height: 0 };
		targets.push(made);
		return made;
	};
	const size = (made: Target, width: number, height: number) => {
		if (made.width === width && made.height === height) return false;
		Object.assign(made, { width, height });
		gl.bindTexture(gl.TEXTURE_2D, made.texture);
		gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, width, height, 0, gl.RGBA, gl.HALF_FLOAT, null);
		gl.bindFramebuffer(gl.FRAMEBUFFER, made.frame);
		gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, made.texture, 0);
		return true;
	};
	/** Instances of numbers, with the lengths of their attributes. */
	const instances = (parts: readonly number[], divisor: number) => {
		const buffer = gl.createBuffer()!, array = gl.createVertexArray()!;
		buffers.push(buffer);
		arrays.push(array);
		gl.bindVertexArray(array);
		gl.bindBuffer(gl.ARRAY_BUFFER, buffer);
		const stride = parts.reduce((sum, part) => sum + part, 0) * 4;
		let offset = 0;
		for (const [index, part] of parts.entries()) {
			gl.enableVertexAttribArray(index);
			gl.vertexAttribPointer(index, part, gl.FLOAT, false, stride, offset);
			gl.vertexAttribDivisor(index, divisor);
			offset += part * 4;
		}
		return { array, fill: (data: Float32Array, use: number) => { gl.bindBuffer(gl.ARRAY_BUFFER, buffer); gl.bufferData(gl.ARRAY_BUFFER, data, use); } };
	};
	const dispose = () => {
		for (const program of programs) gl.deleteProgram(program);
		for (const buffer of buffers) gl.deleteBuffer(buffer);
		for (const array of arrays) gl.deleteVertexArray(array);
		for (const made of targets) gl.deleteFramebuffer(made.frame);
		for (const made of textures) gl.deleteTexture(made);
		if (depthBuffer) gl.deleteRenderbuffer(depthBuffer);
	};
	let depthBuffer: WebGLRenderbuffer | null = null;

	try {
		const sky = link(skyVertex, skyFragment), points = link(farStarVertex, pointFragment), grid = link(skyVertex, gridFragment);
		const balls = bodyFragments.map(fragment => link(bodyVertex, fragment)), glow = link(glowVertex, glowFragment), orbit = link(orbitVertex, orbitFragment);
		const ring = link(ringVertex, ringFragment), belt = link(beltVertex, beltFragment), stalk = link(stalkVertex, stalkFragment);
		const down = link(screenVertex, downFragment), up = link(screenVertex, upFragment), last = link(screenVertex, finalFragment);
		const hazy = link(screenVertex, hazeFragment);
		const empty = gl.createVertexArray()!;
		arrays.push(empty);
		const main = target();
		const blooms = Array.from({ length: bloomLevels }, target);
		depthBuffer = gl.createRenderbuffer();
		const orbits = instances([3, 3, 3, 4, 4], 1), stalks = instances([3, 4], 2), stars = instances([4], 0);

		// The far stars, once and for all.
		const sprinkled = new Float32Array(farStars * 4);
		let seed = 20_011;
		const next = () => (seed = seed * 16_807 % 2_147_483_647) / 2_147_483_647;
		for (let index = 0; index < farStars; index++) {
			const z = 2 * next() - 1, angle = 2 * Math.PI * next(), flat = Math.sqrt(1 - z * z);
			sprinkled.set([flat * Math.cos(angle), flat * Math.sin(angle), z, next() ** 1.7], index * 4);
		}
		stars.fill(sprinkled, gl.STATIC_DRAW);
		const haze = texture(gl.TEXTURE_CUBE_MAP, gl.CLAMP_TO_EDGE);
		gl.texParameteri(gl.TEXTURE_CUBE_MAP, gl.TEXTURE_WRAP_R, gl.CLAMP_TO_EDGE);
		gl.texStorage2D(gl.TEXTURE_CUBE_MAP, 1, gl.RGBA16F, hazeSize, hazeSize);
		let hazed = false;
		/** Draws the haze between the far stars, once and for all. Not before the first picture, because it has to wait for its program. */
		const spread = () => {
			hazed = true;
			const side = gl.createFramebuffer();
			gl.bindFramebuffer(gl.FRAMEBUFFER, side);
			gl.bindVertexArray(empty);
			gl.viewport(0, 0, hazeSize, hazeSize);
			hazy.use();
			for (let index = 0; index < 6; index++) {
				gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_CUBE_MAP_POSITIVE_X + index, haze, 0);
				gl.uniform1i(hazy.at("side"), index);
				gl.drawArrays(gl.TRIANGLES, 0, 3);
			}
			gl.deleteFramebuffer(side);
		};

		let orbitData = new Float32Array(), stalkData = new Float32Array();
		/** What doesn't change as long as the system stays the same. */
		let dressed: { scene: Scene; looks: Look[]; specks: Color[]; lights: (Color | undefined)[]; turned: { prime: Triple; side: Triple }[]; rings: Float32Array[]; storms: { sizes: Float32Array; eyes: Float32Array; edges: Float32Array }[]; layers: number[]; towns: (Float32Array | undefined)[] } | undefined;
		const strips = texture(gl.TEXTURE_2D_ARRAY, gl.CLAMP_TO_EDGE);
		gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
		const chart = texture(gl.TEXTURE_2D, gl.CLAMP_TO_EDGE);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.REPEAT);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR);
		gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
		let charted = false;
		const mostLayers = gl.getParameter(gl.MAX_ARRAY_TEXTURE_LAYERS) as number;
		const dress = (scene: Scene) => {
			const { entries } = scene.model;
			const looks = entries.map(entry => entry.look);
			// One strip for each giant and then its rings. No known system has more than there can be.
			const all: Float32Array[] = [], layers = entries.map(({ look, ringLooks }) => {
				const own = all.length;
				if (look.clouds || ringLooks.length) all.push(look.clouds ? giantStrip(look) : new Float32Array(stripLength * 4), ...ringLooks.map(ringStrip));
				return own;
			}).map(layer => Math.min(layer, mostLayers - 5));
			const bytes = new Uint8Array(Math.min(mostLayers, all.length + 5) * stripLength * 4);
			all.slice(0, mostLayers).forEach((strip, layer) => strip.forEach((part, place) => { bytes[layer * stripLength * 4 + place] = Math.round(255 * Math.min(1, Math.max(0, part))); }));
			gl.bindTexture(gl.TEXTURE_2D_ARRAY, strips);
			gl.texImage3D(gl.TEXTURE_2D_ARRAY, 0, gl.RGBA8, stripLength, 1, bytes.length / stripLength / 4, 0, gl.RGBA, gl.UNSIGNED_BYTE, bytes);
			gl.generateMipmap(gl.TEXTURE_2D_ARRAY);
			if (!charted && looks.some(({ world }) => world?.earth)) {
				gl.bindTexture(gl.TEXTURE_2D, chart);
				gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, earthWidth, earthHeight, 0, gl.RGBA, gl.UNSIGNED_BYTE, earthMap());
				gl.generateMipmap(gl.TEXTURE_2D);
				charted = true;
			}
			return {
				layers, storms: looks.map(({ clouds }) => {
					const storms = clouds?.storms.slice(0, mostStorms) ?? [], turn = Math.PI / 180;
					return {
						sizes: new Float32Array(storms.flatMap(({ latitude, longitude, wide, high }) => [Math.sin(latitude * turn), longitude * turn, wide, high])),
						eyes: new Float32Array(storms.flatMap(storm => storm.color)), edges: new Float32Array(storms.flatMap(storm => storm.edge)),
					};
				}),
				scene, looks, specks: looks.map(speckOf), lights: entries.map(entry => entry.kind === "star" ? lightOf(entry.body) : undefined),
				towns: entries.map(({ lights }) => lights?.towns.length ? new Float32Array(lights.towns.slice(0, mostTowns).flat()) : undefined),
				turned: scene.poles.map(aroundPole),
				rings: entries.map(({ rings }, index) => new Float32Array(rings.length * 4).fill(looks[index]!.seed)),
			};
		};

		const draw = ({ scene, view, viewport, ratio: wanted, time, backdrop, star, grown, detail, plane, selected, hovered, flat, sharp, only, ...options }: Picture) => {
			if (gl.isContextLost() || !right()) return false;
			if (!hazed) spread();
			const { width, height, ratio } = drawnPixels(viewport, wanted, sharp);
			if (canvas.width !== width || canvas.height !== height) [canvas.width, canvas.height] = [width, height];
			if (size(main, width, height)) {
				gl.bindRenderbuffer(gl.RENDERBUFFER, depthBuffer);
				gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, width, height);
				gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, depthBuffer);
				if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) return false;
				blooms.forEach((made, level) => size(made, Math.max(1, width >> level + 1), Math.max(1, height >> level + 1)));
			}
			if (dressed?.scene !== scene) dressed = dress(scene);
			const { looks, specks, lights, turned, rings, storms, layers, towns } = dressed;
			const { model, layout, shown: { place, screen, size: sizes, disc, pixels, visible } } = scene;
			// Orbits and all that belongs to them are gone before the bodies have moved far.
			const lines = detail * Math.max(0, 1 - 3.5 * flat.share);
			const seen = (x: number, y: number, z: number): Triple => [0, 1, 2].map(axis => view.right[axis]! * x + view.up[axis]! * y - view.forward[axis]! * z) as unknown as Triple;
			const toward = (from: Triple, to: Triple): Triple => {
				const way = [0, 1, 2].map(axis => from[axis]! + (to[axis]! - from[axis]!) * flat.share) as unknown as Triple;
				return times(way, 1 / Math.max(length(way), 1e-9));
			};
			const side = flat.spots?.down ? seen(-0.34, 0.78, 0.5) : seen(-0.78, 0.36, 0.5);
			const poleOf = (index: number): Triple => {
				if (!flat.share) return scene.poles[index]!;
				const roll = (looks[index]!.seed * 7.7 % 1 - 0.5) * 0.62;
				const up: Triple = scene.poles[index]!;
				// Whichever side is nearer to being up, so that nothing turns over on the way.
				return toward(up[0] * view.up[0] + up[1] * view.up[1] + up[2] * view.up[2] < 0 ? times(up, -1) : up, seen(Math.sin(roll) * 0.96, Math.cos(roll) * 0.96, 0.27));
			};
			const { nodes } = model.orrery;
			const unit = 1 / view.distance;
			const at = (index: number): Triple => [place[index * 3]! * unit, place[index * 3 + 1]! * unit, place[index * 3 + 2]! * unit];
			const begin = (program: Program) => {
				program.use();
				gl.uniform3f(program.at("right"), ...view.right);
				gl.uniform3f(program.at("up"), ...view.up);
				gl.uniform3f(program.at("forward"), ...view.forward);
				gl.uniform4f(program.at("lens"), 2 * view.focal / viewport.width, 2 * view.focal / viewport.height, 2 * view.cx / viewport.width - 1, 1 - 2 * view.cy / viewport.height);
				gl.uniform2f(program.at("screen"), viewport.width, viewport.height);
			};
			gl.bindFramebuffer(gl.FRAMEBUFFER, main.frame);
			gl.viewport(0, 0, width, height);
			gl.depthMask(true);
			gl.clearColor(0, 0, 0, 0);
			gl.clearDepth(1);
			gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
			gl.disable(gl.DEPTH_TEST);
			gl.disable(gl.BLEND);
			gl.bindVertexArray(empty);
			const add = () => gl.blendFuncSeparate(gl.ONE, gl.ONE, gl.ZERO, gl.ONE);
			const cover = () => gl.blendFunc(gl.ONE, gl.ONE_MINUS_SRC_ALPHA);
			if (backdrop > 0) {
				begin(sky);
				gl.uniform1f(sky.at("share"), backdrop);
				gl.bindTexture(gl.TEXTURE_CUBE_MAP, haze);
				gl.drawArrays(gl.TRIANGLES, 0, 3);
				gl.enable(gl.BLEND);
				add();
				begin(points);
				gl.uniform1f(points.at("ratio"), ratio);
				gl.uniform1f(points.at("share"), backdrop);
				gl.bindVertexArray(stars.array);
				gl.drawArrays(gl.POINTS, 0, farStars);
				gl.bindVertexArray(empty);
			}
			gl.enable(gl.BLEND);
			gl.enable(gl.DEPTH_TEST);
			gl.depthFunc(gl.LEQUAL);

			// Spheres.
			cover();
			for (const ball of balls) {
				begin(ball);
				gl.uniform1i(ball.at("chart"), 2);
			}
			let body = balls.at(-1)!;
			gl.activeTexture(gl.TEXTURE2);
			gl.bindTexture(gl.TEXTURE_2D, chart);
			gl.activeTexture(gl.TEXTURE0);
			const shareOf = (index: number) => visible[index]! * (lights[index] ? star : detail);
			const onScreen = (index: number, reach: number) => screen[index * 3 + 2]! > 0
				&& screen[index * 3]! > -reach && screen[index * 3]! < viewport.width + reach && screen[index * 3 + 1]! > -reach && screen[index * 3 + 1]! < viewport.height + reach;
			const lightOn = (index: number): { light: Triple; shine: Color } => {
				const source = scene.lightFor(index);
				if (flat.share > 0) {
					const star = flat.spots!.star[index]!;
					const way: Triple = source < 0 || flat.share >= 1 ? side : [0, 1, 2].map(axis => place[source * 3 + axis]! - place[index * 3 + axis]!) as unknown as Triple;
					return { light: toward(times(way, 1 / Math.max(length(way), 1e-30)), side), shine: lights[star] ?? lights[source] ?? [1, 1, 1] };
				}
				if (source < 0) return { light: times(view.forward, -1), shine: [1, 1, 1] };
				const way = [0, 1, 2].map(axis => place[source * 3 + axis]! - place[index * 3 + axis]!) as unknown as Triple;
				return { light: times(way, 1 / Math.max(length(way), 1e-30)), shine: lights[source]! };
			};
			const nearest = Array.from({ length: scene.count }, (_, index) => index).filter(index => pixels[index]! > 0 && shareOf(index) > 0.004 && onScreen(index, pixels[index]! * 3 + 40));
			for (const index of nearest) {
				const look = looks[index]!, program = drawnBy(look.surface);
				if (only !== undefined && only !== program) continue;
				if (body !== balls[program]) (body = balls[program]!).use();
				// A body that is only beginning to show must not hide the light behind it.
				gl.depthMask(shareOf(index) > 0.9);
				const { light, shine } = lights[index] ? { light: poleOf(index), shine: [1, 1, 1] as Color } : lightOn(index);
				gl.uniform3f(body.at("center"), ...at(index));
				gl.uniform1f(body.at("size"), sizes[index]! * unit);
				gl.uniform1f(body.at("pixels"), pixels[index]!);
				gl.uniform1f(body.at("margin"), look.surface === surface.hole ? 3 : look.air[0] + look.air[2] > 0 && look.surface !== surface.star && pixels[index]! > 8 ? 1.09 + 0.07 * (look.sky?.dense ?? look.world?.dense ?? 0.6) : 1 + 1.5 / pixels[index]!);
				gl.uniform1i(body.at("kind"), look.surface);
				gl.uniform3f(body.at("base"), ...look.base);
				gl.uniform3f(body.at("speck"), ...specks[index]!);
				gl.uniform3f(body.at("second"), ...look.second);
				gl.uniform3f(body.at("detail"), ...look.detail);
				gl.uniform3f(body.at("air"), ...look.air);
				const { sky } = look;
				gl.uniform4f(body.at("haze"), ...(sky?.haze ?? look.air), sky?.cover ?? 0);
				gl.uniform4f(body.at("wisps"), ...(sky?.other ?? look.air), sky?.stir ?? 0);
				const { fresh, heat, world } = look;
				gl.uniform1f(body.at("dense"), sky?.dense ?? world?.dense ?? 0.6);
				gl.uniform4f(body.at("world"), world?.sea ?? 0, world?.ice ?? 0, world?.dry ?? 0, world?.cloud ?? 0);
				gl.uniform1f(body.at("lean"), world?.lean ?? 0);
				gl.uniform4f(body.at("fresh"), ...(fresh?.color ?? look.base), fresh?.much ?? 0);
				gl.uniform1i(body.at("way"), world?.earth ? 5 : fresh ? ways[fresh.kind] : 0);
				gl.uniform4f(body.at("heat"), ...(heat?.color ?? look.base), heat?.much ?? 0);
				gl.uniform1f(body.at("young"), look.young ?? 0);
				gl.uniform3f(body.at("light"), ...light);
				gl.uniform3f(body.at("shine"), ...shine);
				gl.uniform3f(body.at("pole"), ...poleOf(index));
				gl.uniform1f(body.at("seed"), look.seed);
				gl.uniform1f(body.at("rough"), look.rough);
				gl.uniform1f(body.at("layer"), layers[index]!);
				const ovals = storms[index]!, stormy = ovals.sizes.length / 4;
				gl.uniform1i(body.at("stormCount"), pixels[index]! > 12 ? stormy : 0);
				if (stormy) {
					gl.uniform4fv(body.at("storms[0]"), ovals.sizes);
					gl.uniform3fv(body.at("eyes[0]"), ovals.eyes);
					gl.uniform3fv(body.at("edges[0]"), ovals.edges);
				}
				gl.uniform1f(body.at("glow"), look.glow);
				gl.uniform1f(body.at("share"), shareOf(index));
				const entry = model.entries[index]!;
				const lit = pixels[index]! > 12 ? towns[index] : undefined;
				gl.uniform1i(body.at("townCount"), lit ? lit.length / 4 : 0);
				if (lit) gl.uniform4fv(body.at("towns[0]"), lit);
				gl.uniform1f(body.at("spread"), pixels[index]! > 12 ? entry.lights?.spread ?? 0 : 0);
				const spans = rings[index]!;
				entry.rings.forEach((one, number) => {
					const [from, to] = ringSpan(scene, index, one.inner_radius_km!, one.outer_radius_km!);
					const by = disc[index]! / sizes[index]!;
					spans.set([from * by, to * by, layers[index]! + 1 + number], number * 4);
				});
				const count = pixels[index]! > 9 ? Math.min(4, entry.rings.length) : 0;
				gl.uniform1i(body.at("ringCount"), count);
				if (count) gl.uniform4fv(body.at("rings[0]"), spans.subarray(0, count * 4));
				gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
			}
			gl.depthMask(false);

			if (options.grid > 0 && lines > 0) {
				// The derivative of a point on the plane is exact in the shader, but its place in a cell only here.
				const { ls, fine } = gridCell(view.distance);
				const middle = scene.middle(options.camera);
				const cells = [ls, ls * 10].map(cell => cell / lightSecondsPerAu);
				begin(grid);
				add();
				const tint: Color = options.measured ? [0.4, 0.3, 0.22] : [0.3, 0.23, 0.17];
				gl.uniform3f(grid.at("tint"), ...tint);
				gl.uniform1f(grid.at("height"), plane * unit);
				gl.uniform2f(grid.at("cell"), cells[0]! * unit, cells[1]! * unit);
				gl.uniform2f(grid.at("weight"), 0.75 * fine, 1);
				gl.uniform2fv(grid.at("origin[0]"), cells.flatMap(cell => [middle[0] / cell % 1, middle[1] / cell % 1]));
				gl.uniform1f(grid.at("reach"), 3);
				gl.uniform1f(grid.at("share"), lines * options.grid);
				gl.drawArrays(gl.TRIANGLES, 0, 3);
			}

			// Orbits.
			if (orbitData.length < nodes.length * orbitFloats) orbitData = new Float32Array(nodes.length * orbitFloats);
			let count = 0;
			for (let index = 0; index < nodes.length; index++) {
				const node = nodes[index]!;
				// The orbit of what the camera is beside is a straight line through everything, so it steps back.
				const past = node.semiMajorAxis * layout.orbit[index]! / view.distance;
				const shows = lines && scene.orbitShows(index, view) * lines * (0.22 + 0.78 / (1 + (past / 12) ** 2));
				if (shows <= 0.004) continue;
				const entry = model.entries[index]!;
				const { axes } = node;
				const by = layout.orbit[index]! * unit;
				const { start, anomaly, trail } = scene.orbitLine(index, time);
				const marked = orbitOf(model, index, selected) || orbitOf(model, index, hovered);
				// That of a pair is as clear as that of a star, unless the camera is beside the pair and it leads out of the view.
				const tint = marked ? pale : entry.kind === "star" ? amber.map((part, one) => (part + lights[index]![one]!) / 2) : amber;
				const strength = (marked ? 1.35 : entry.kind === "barycenter" ? 0.4 + (entry.pair ? 0.55 / (1 + (past / 0.4) ** 4) : 0) : entry.moon ? 0.72 : 0.95) * (node.orbit === "approximate" && !marked ? 0.75 : 1);
				orbitData.set([
					...times(start, unit), axes[0]! * by, axes[1]! * by, axes[2]! * by, axes[3]! * by, axes[4]! * by, axes[5]! * by,
					Math.cos(anomaly), Math.sin(anomaly), trail, +(node.place !== "unknown"), ...tint, shows * strength,
				], count++ * orbitFloats);
			}
			if (count) {
				begin(orbit);
				add();
				gl.bindVertexArray(orbits.array);
				orbits.fill(orbitData.subarray(0, count * orbitFloats), gl.DYNAMIC_DRAW);
				gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 2 * (orbitSegments + 1), count);
				gl.bindVertexArray(empty);
			}

			if (options.stalks && lines > 0) {
				if (stalkData.length < scene.count * stalkFloats) stalkData = new Float32Array(scene.count * stalkFloats);
				let standing = 0;
				for (const index of nearest) {
					const share = shareOf(index);
					if (index === model.orrery.root || share < 0.05) continue;
					const top = at(index);
					stalkData.set([...top, top[0], top[1], plane * unit, share * (index === selected ? 1.6 : 0.8)], standing++ * stalkFloats);
				}
				if (standing) {
					begin(stalk);
					add();
					gl.uniform3f(stalk.at("tint"), ...steel);
					gl.bindVertexArray(stalks.array);
					stalks.fill(stalkData.subarray(0, standing * stalkFloats), gl.DYNAMIC_DRAW);
					gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, standing * 2);
					gl.bindVertexArray(empty);
				}
			}

			// Belts and rings, the farthest first.
			for (const { index, belts } of model.entries) {
				if (!belts.length || Number.isNaN(place[index * 3]) || lines <= 0 || scene.away[index]) continue;
				belts.forEach((one, number) => {
					const by = layout.belt[index]![number]! * unit / kmPerAu;
					const outer = one.outer_radius_km! * by;
					// A belt with most of its width gone still shows as one.
					const inner = Math.max(0, Math.min(one.inner_radius_km! * by, outer * 0.94));
					const reach = outer * view.focal / Math.max(0.05, screen[index * 3 + 2]! * unit);
					if (reach < 20) return;
					begin(belt);
					add();
					gl.uniform3f(belt.at("center"), ...at(index));
					gl.uniform3f(belt.at("pole"), ...scene.poles[index]!);
					gl.uniform3f(belt.at("prime"), ...turned[index]!.prime);
					gl.uniform3f(belt.at("side"), ...turned[index]!.side);
					gl.uniform3f(belt.at("tint"), ...ringColors(one.class)[1]);
					gl.uniform2f(belt.at("span"), inner, outer);
					gl.uniform1f(belt.at("seed"), looks[index]!.seed * 0.5 + number * 0.1);
					gl.uniform1f(belt.at("ratio"), ratio);
					gl.uniform1f(belt.at("share"), lines * Math.min(1, reach / 60 - 0.2));
					gl.drawArrays(gl.POINTS, 0, beltRocks);
				});
			}
			const ringed = nearest.filter(index => model.entries[index]!.rings.length && pixels[index]! > 1.5 && scene.drawnReach(index) > sizes[index]!)
				.sort((a, b) => screen[b * 3 + 2]! - screen[a * 3 + 2]!);
			if (ringed.length) {
				begin(ring);
				cover();
				for (const index of ringed) {
					const { light, shine } = lightOn(index);
					const pole = poleOf(index);
					const { prime, side } = flat.share ? aroundPole(pole) : turned[index]!;
					gl.uniform3f(ring.at("center"), ...at(index));
					gl.uniform1f(ring.at("size"), disc[index]! * unit);
					gl.uniform3f(ring.at("prime"), ...prime);
					gl.uniform3f(ring.at("side"), ...side);
					gl.uniform3f(ring.at("pole"), ...pole);
					gl.uniform3f(ring.at("light"), ...light);
					gl.uniform3f(ring.at("shine"), ...shine);
					gl.uniform1f(ring.at("share"), shareOf(index));
					model.entries[index]!.rings.forEach((one, number) => {
						gl.uniform2f(ring.at("span"), ...ringSpan(scene, index, one.inner_radius_km!, one.outer_radius_km!));
						gl.uniform1f(ring.at("seed"), model.entries[index]!.ringLooks[number]!.seed);
						gl.uniform1f(ring.at("layer"), layers[index]! + 1 + number);
						gl.drawArrays(gl.TRIANGLE_STRIP, 0, 2 * (ringSegments + 1));
					});
				}
			}

			// The light around stars.
			begin(glow);
			add();
			for (const index of scene.stars) {
				const look = looks[index]!;
				const radius = pixels[index]!;
				if (!(radius > 0) || !look.glow || !shareOf(index)) continue;
				const wide = Math.min(radius * 7.5 + 12 * grown, radius * 1.4 + 0.42 * viewport.height);
				if (!onScreen(index, wide)) continue;
				gl.uniform3f(glow.at("center"), ...at(index));
				gl.uniform1f(glow.at("size"), wide);
				gl.uniform1f(glow.at("inner"), Math.min(0.95, radius / wide));
				gl.uniform1f(glow.at("pixels"), radius);
				gl.uniform1f(glow.at("seed"), look.seed);
				gl.uniform3f(glow.at("tint"), ...times(starLook(model.entries[index]!.body.class).air, look.glow * shareOf(index) * 0.95));
				gl.drawArrays(gl.TRIANGLE_STRIP, 0, 4);
			}

			// What is bright shines on its surroundings.
			gl.disable(gl.BLEND);
			gl.disable(gl.DEPTH_TEST);
			gl.activeTexture(gl.TEXTURE0);
			down.use();
			blooms.forEach((made, level) => {
				const from = level ? blooms[level - 1]! : main;
				gl.bindFramebuffer(gl.FRAMEBUFFER, made.frame);
				gl.viewport(0, 0, made.width, made.height);
				gl.bindTexture(gl.TEXTURE_2D, from.texture);
				gl.uniform2f(down.at("texel"), 1 / from.width, 1 / from.height);
				gl.uniform1i(down.at("first"), +!level);
				gl.drawArrays(gl.TRIANGLES, 0, 3);
			});
			up.use();
			gl.enable(gl.BLEND);
			gl.blendFunc(gl.ONE, gl.ONE);
			for (let level = bloomLevels - 1; level > 0; level--) {
				const from = blooms[level]!, to = blooms[level - 1]!;
				gl.bindFramebuffer(gl.FRAMEBUFFER, to.frame);
				gl.viewport(0, 0, to.width, to.height);
				gl.bindTexture(gl.TEXTURE_2D, from.texture);
				gl.uniform2f(up.at("texel"), 1 / from.width, 1 / from.height);
				gl.uniform1f(up.at("gain"), 0.78);
				gl.drawArrays(gl.TRIANGLES, 0, 3);
			}
			gl.disable(gl.BLEND);
			gl.bindFramebuffer(gl.FRAMEBUFFER, null);
			gl.viewport(0, 0, width, height);
			last.use();
			gl.uniform1i(last.at("bloom"), 1);
			gl.uniform1f(last.at("glare"), 0.3);
			gl.activeTexture(gl.TEXTURE1);
			gl.bindTexture(gl.TEXTURE_2D, blooms[0]!.texture);
			gl.activeTexture(gl.TEXTURE0);
			gl.bindTexture(gl.TEXTURE_2D, main.texture);
			gl.drawArrays(gl.TRIANGLES, 0, 3);
			return true;
		};
		/** Resolves once the programs are there, without holding up the page until that time if the browser can do that. False if they are wrong. */
		const compiled = (until: number) => new Promise<boolean>(resolve => {
			const look = () => {
				if (parallel && !gl.isContextLost() && performance.now() < until && programs.some(program => gl.getProgramParameter(program, parallel.COMPLETION_STATUS_KHR) === false)) return void setTimeout(look, 8);
				resolve(gl.isContextLost() || right());
			};
			look();
		});
		/** Clears the picture, and resolves once the graphics card is done with all that it was asked for, or at that time. */
		const finish = (until: number) => new Promise<void>(resolve => {
			gl.bindFramebuffer(gl.FRAMEBUFFER, null);
			gl.clearColor(0, 0, 0, 0);
			gl.clear(gl.COLOR_BUFFER_BIT);
			const done = gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0);
			gl.flush();
			const look = () => {
				if (done && !gl.isContextLost() && performance.now() < until && gl.getSyncParameter(done, gl.SYNC_STATUS) !== gl.SIGNALED) return void window.setTimeout(look, 8);
				gl.deleteSync(done);
				resolve();
			};
			look();
		});
		const asked: { done: WebGLSync | null; at: number; tell: (ms?: number) => void }[] = [];
		let looked = 0, finished = 0;
		const look = () => {
			const now = performance.now();
			if (now - looked > longestLook || document.hidden || gl.isContextLost()) {
				for (const { done, tell } of asked.splice(0)) {
					gl.deleteSync(done);
					tell();
				}
				return;
			}
			const there = asked.findIndex(({ done }) => !done || gl.getSyncParameter(done, gl.SYNC_STATUS) !== gl.SIGNALED), ready = asked.splice(0, there < 0 ? asked.length : there);
			ready.forEach(({ done, at, tell }, index) => {
				// It was ready at some time between the two looks.
				const end = looked + (now - looked) * (index + 1) / (ready.length + 1);
				gl.deleteSync(done);
				tell(end - Math.max(at, finished));
				finished = end;
			});
			looked = now;
			if (asked.length) setTimeout(look, 2);
		};
		/**
		 * How many milliseconds the graphics card works on the picture that it was just asked for, without those before that it
		 * still had to draw. Undefined if nobody can say because the page did something else in between, or nobody looks at it.
		 */
		const timed = () => new Promise<number | undefined>(tell => {
			const at = performance.now();
			asked.push({ done: gl.fenceSync(gl.SYNC_GPU_COMMANDS_COMPLETE, 0), at, tell });
			gl.flush();
			if (asked.length > 1) return;
			looked = at;
			setTimeout(look, 2);
		});
		return { draw, compiled, finish, timed, dispose };
	} catch (error) {
		dispose();
		console.warn(error);
		return undefined;
	}
}
export type Renderer = NonNullable<ReturnType<typeof createRenderer>>;

/** Two directions in the plane that a body turns in. */
function aroundPole(pole: Triple) {
	const flat = cross(pole, Math.abs(pole[0]) < 0.9 ? [1, 0, 0] : [0, 1, 0]);
	const prime = times(flat, 1 / length(flat));
	return { prime, side: cross(pole, prime) };
}

/** From where to where a ring reaches, in radii of the disc that it goes with. */
function ringSpan(scene: Scene, index: number, inner: number, outer: number): [number, number] {
	const radius = radiusKm(scene.model.entries[index]!);
	const by = scene.layout.ring[index]!;
	const reach = (km: number) => Math.max(1.02, 1 + (km / radius - 1) * by);
	const [from, to] = [reach(inner), reach(outer)];
	return [from, Math.max(to, from + 0.02)];
}
