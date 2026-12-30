// WebGL2 Explorer. Keep the selected world-space frame on the GPU across camera
// moves. Accumulate surface density in a floating-point target, tone-map it
// once, then add the resolved stars at device resolution.
import { DistantLight } from "./sky";
import { defaultBudgets } from "./select";
import type { CellLayer } from "./layers";
import type { TileImages } from "./tile-fade";
import { drawFadeFrom, projection, type Camera, type Vec3, type Viewport } from "./camera";
import {
	ageStops, background, brightDensity, cloudFade, cloudFloor, cloudExposure, closeness, maxCoreRadius, localStarShare, rimTone, spaceGamma, grazing,
	densityStops, deviceSize, distantColor,
	flatHazeSpacing, flatHazeMax, maxCellStars, diskStarFade, diskStops, hazeGlow, hazeLift, hazeLimit, hazeOpacity, heightSpan, itemColor, itemRadius, scannedLight, shareStops, unknownColor,
	closeStarGain, closeStarRadius, skyGlow, splitHeight, splitJitter, splitVariance,
	nightColor, populatedPixel, starDepthScale, starFade, starPixel, toneGamma, toneRange, type Frame,
} from "./splat";

const number = (n: number) => n.toFixed(8);
const rgb = (hex: string) => `vec3(${[1, 3, 5].map(i => number(parseInt(hex.slice(i, i + 2), 16) / 255))})`;
const header = `#version 300 es
precision highp float;
precision highp int;
`;
const common = `
layout(location=0) in vec4 item; // position, cell edge
layout(location=1) in vec4 stats; // crowding, sigma Y, system count or -(source index + 1), star radius
layout(location=2) in vec4 tint;
layout(location=3) in uint seed;
layout(location=4) in vec2 ages; // known count and sum of age values, stale count or count without a scan
uniform bool orthographic, realistic;
uniform mat3 basis;
uniform vec3 eye;
uniform vec2 viewport;
uniform float focal, distanceLy, farLy, nearLy, closeUp, dpr, localShare;
uniform vec2 heights;
uniform float visibility[${defaultBudgets.tiles}];

float randomUnit(uint t) {
	t = (t ^ (t >> 16)) * 0x7feb352du;
	t = (t ^ (t >> 15)) * 0x846ca68bu;
	return float(t ^ (t >> 16)) / 4294967296.0;
}

void main() {
	gl_Position = vec4(2., 2., 2., 1.);
	vec3 delta = item.xyz - eye;
	vec3 view = orthographic ? vec3(delta.xz, distanceLy) : basis * delta;
	float fade = 1.;
	if (!orthographic) {
		float range = length(delta);
		if (view.z <= nearLy || range >= farLy) return;
		fade -= smoothstep(farLy * ${number(drawFadeFrom)}, farLy, range);
		fade *= mix(localShare * localShare, 1., smoothstep(0.32, 0.82, view.z / distanceLy));
	}
	float k = focal / view.z;
	vec2 center = view.xy * k;
	float edge = item.w * k;
	float thickness = !orthographic && stats.z < 0. ? min(1., ${number(heightSpan)} * stats.y / item.w) : 0.;
	float areaScale = length(vec2(basis[1].z, thickness * basis[1].y));
	float spacing = edge * sqrt(areaScale / stats.x);
	vec2 transition = realistic ? vec2(${diskStarFade.map(number).join(", ")}) : vec2(${starFade.map(number).join(", ")});
	float resolved = stats.z > 0. && (!orthographic || (realistic && stats.z > ${number(maxCellStars)})) ? 0. : smoothstep(transition.x, transition.y, spacing);
	bool cell = stats.z > 0.;
	float detail = cell ? 1. : visibility[int(-stats.z) - 1];
`;

const cloudVertex = header + `uniform bool splitCells;
out vec2 offset;
flat out vec4 weight;
` + common + `
	if (realistic && resolved * detail >= 1.) return;
	// Project the cell's X/Z width and measured vertical variance through
	// the perspective Jacobian. In particular, tall columns along the
	// sightline can fan out off axis, even in a nearly top-down view.
	vec2 ratio = orthographic ? vec2(0.) : view.xy / view.z;
	vec3 dx = vec3(1., 0., -ratio.x) * basis;
	vec3 dy = vec3(0., 1., -ratio.y) * basis;
	// Use a common minimum width across neighboring tile levels.
	float ground = cell ? max(1.75, 0.56 * edge * max(1., inversesqrt(stats.x))) : 0.;
	// Use the same projected spacing across tile levels. Broaden the
	// unresolved outskirts without blurring the core or changing mass.
	if (orthographic && realistic && cell)
		ground = max(ground, min(${number(flatHazeMax)}, spacing * ${number(flatHazeSpacing)}));
	float vertical = cell && !orthographic ? stats.y * k : 0.;
	float share = 1.;
	if (cell && splitCells) {
		// Three instances share the same cell. Keep their center of mass
		// fixed and subtract the pair's variance from the kernel variance.
		int side = gl_InstanceID % 3 - 1;
		float variance = ${number(splitVariance)} * smoothstep(0.5, 2., vertical * abs(basis[1].y) / ground);
		if (side != 0 && variance == 0.) return;
		float h = mix(${splitHeight.map(number).join(", ")}, randomUnit(seed));
		float pair = variance / (h * h);
		share = side == 0 ? 1. - pair : 0.5 * pair;
		if (side != 0) {
			vec2 jitter = (vec2(randomUnit(seed+1u), randomUnit(seed+2u)) - 0.5) * ${number(splitJitter)} * edge;
			vec3 shift = vec3(jitter.x, h * vertical, jitter.y);
			center += float(side) * vec2(dot(dx, shift), dot(dy, shift));
		}
		vertical *= sqrt(1. - variance);
	}
	vec3 sigma = vec3(ground, vertical, ground);
	dx *= sigma;
	dy *= sigma;
	// Low-pass even a subpixel splat. Leaves already have exact heights.
	float floorPx = cell ? 0.75 : max(1.75, 0.56 * spacing);
	float xx = dot(dx, dx) + floorPx * floorPx;
	float yy = dot(dy, dy) + floorPx * floorPx;
	float xy = dot(dx, dy);
	// Cholesky factor maps a unit disc to this ellipse. Dividing by
	// its determinant keeps the integrated weight independent of tilt.
	float a = sqrt(xx), b = xy / a, c = sqrt(max(yy - b*b, 0.01));
	float count = cell ? stats.z : 1.;
	float gain = k*k * fade * share / (6.2134 * a*c);
	if (realistic) {
		weight = vec4(count * (1. - resolved * detail) * gain, 0., 0., 0.);
	} else {
		// Add counts before computing ratios. Unknown ages still contribute
		// to density but never to the denominator of the age or stale share.
		float dim = resolved * detail > 0. ? smoothstep(${cloudFade.map(x => number(Math.log(x))).join(", ")}, log(spacing)) : 0.;
		weight = vec4(count, count * dim, ages) * gain;
	}
	offset = (vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.) * 3.;
	vec2 pixel = center + mat2(a, b, 0., c) * offset;
	gl_Position = vec4(pixel * 2. / viewport, 0., 1.);
}`;

const cloudFragment = header + `
in vec2 offset;
flat in vec4 weight;
out vec4 color;
void main() {
	float r2 = dot(offset, offset);
	if (r2 > 9.) discard;
	color = weight * exp(-0.5 * r2);
}`;

const starVertex = header + `flat out vec4 light;
` + common + `
	gl_PointSize = 1.;
	// Only the flat map uses seeded representatives for aggregate cells.
	if (cell) {
		if (float(gl_VertexID) >= stats.z || resolved <= 0.) return;
		uint h = (seed + uint(gl_VertexID)) * 0x85ebca6bu;
		center += (vec2(randomUnit(h+1u), randomUnit(h+2u)) - 0.5) * edge;
	}
	float threshold = 0.1 + 0.8 * randomUnit(seed);
	float reveal = smoothstep(threshold - 0.1, threshold + 0.1, closeUp);
	float opacity = mix(resolved, 1., reveal) * fade * detail;
	if (opacity < 0.005) return;
	float depth = clamp(sqrt(distanceLy / view.z), ${starDepthScale.map(number).join(", ")});
	float radius = (1. + 1.2 * smoothstep(10., 34., spacing)) * depth * stats.w;
	if (realistic) {
		radius *= mix(1., ${number(closeStarRadius)}, closeUp);
		opacity *= mix(1., ${number(closeStarGain)}, closeUp);
	}
	if (!orthographic) {
		if (realistic) {
			float sparkle = pow(randomUnit(seed + 3u), 7.);
			opacity *= 0.78 + 1.65 * sparkle;
			radius *= 0.62 + 0.23 * closeUp + 0.87 * sparkle;
			radius = min(radius, ${number(maxCoreRadius)} * (0.75 + 0.25 * closeUp));
		} else radius *= 0.67;
	}
	gl_PointSize = (realistic ? 6. : 2.) * radius * dpr + 1.;
	gl_Position = vec4(center * 2. / viewport, 0., 1.);
	light = vec4(tint.rgb, opacity);
}`;

// Texture belongs to the immutable root, never to whichever descendants
// happen to be loaded. Fade it out before individual systems resolve.
const dustVertex = header + `flat out vec4 light;
uniform float lift;
` + common + `
	gl_PointSize = 1.;
	if (float(gl_VertexID) >= stats.z) return;
	uint h = (seed + uint(gl_VertexID)) * 0x85ebca6bu;
	int index = (gl_VertexID * 5 + int(seed & 15u)) & 15;
	vec2 bin = vec2(index & 3, index >> 2);
	vec2 xz = (bin + vec2(randomUnit(h+1u), randomUnit(h+2u))) * 0.25 - 0.5;
	float y = (randomUnit(h+3u) + randomUnit(h+4u) + randomUnit(h+5u) - 1.5) * 2. * stats.y;
	y = clamp(item.y + y, heights.x, heights.y) - item.y;
	if (orthographic) view.xy += xz * item.w;
	else view += basis * vec3(xz.x * item.w, y, xz.y * item.w);
	if (view.z <= nearLy) return;
	float span = item.w * focal / view.z;
	float area = span * span * areaScale / 16.;
	float strength = smoothstep(0., 12., log2(1. + 65536. * stats.z / (item.w * item.w)));
	float variation = randomUnit(h+6u);
	float dust = (0.075 + 0.52 * pow(variation, 6.)) * strength * min(1., area / 8.)
		* (1. - smoothstep(24., 60., span)) * fade * lift;
	if (dust < 0.005) return;
	gl_PointSize = 4.92 * dpr + 1.;
	gl_Position = vec4(view.xy * focal / view.z * 2. / viewport, 0., 1.);
	light = vec4(1., 1., 1., dust);
}`;

const starFragment = header + `
flat in vec4 light;
uniform bool luminous, diffraction;
out vec4 color;
void main() {
	if (!luminous) {
		// Alpha blend the analytical marker so overlap preserves its hue.
		vec2 p = gl_PointCoord * 2. - 1.;
		float falloff = max(0., 1. - dot(p, p));
		color = vec4(light.rgb, falloff * falloff * light.a);
		return;
	}
	vec2 d = (gl_PointCoord - 0.5) * 6.;
	float r2 = dot(d, d);
	float core = exp(-2.7 * r2);
	float halo = max(0., exp(-0.52 * r2) - 0.01);
	float axes = diffraction ? exp(-0.36 * r2 - 9. * min(d.x*d.x, d.y*d.y)) * min(1., light.a) : 0.;
	vec3 tint = diffraction ? vec3(1., 0.78, 0.58) * 0.16 : vec3(0.13);
	color = vec4((light.rgb * (core + tint * halo + 0.18 * axes) + 0.26 * core * core) * light.a, 1.);
}`;

const screenVertex = header + `
out vec2 uv;
void main() {
	uv = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
	gl_Position = vec4(uv * 2. - 1., 0., 1.);
}`;
const fadeFragment = header + `
uniform sampler2D previousMap, nextMap;
uniform float share;
in vec2 uv;
out vec4 color;
void main() {
	color = mix(texture(previousMap, uv), texture(nextMap, uv), share);
}`;
const screenFragment = header + `
uniform highp sampler2D cloud, distant;
uniform float exposure, rim;
uniform bool backdrop;
uniform float boost;
uniform float lift, closeUp, gain;
uniform vec4 sky; // half-angle tangents, forward Y and up Y
uniform bool realistic, hued, potential;
uniform vec3 ramp[5];
in vec2 uv;
out vec4 color;
vec3 shade(float t) {
	float x = 4. * clamp(t, 0., 1.);
	int i = min(3, int(x));
	return mix(ramp[i], ramp[i+1], x - float(i));
}
void main() {
	vec4 sums = texture(cloud, uv);
	vec3 ground = realistic ? ${rgb(nightColor)} : ${rgb(background)};
	if (realistic && closeUp > 0.) {
		vec2 ray = (2. * uv - 1.) * sky.xy;
		float vertical = sky.z + ray.y * sky.w;
		float latitude2 = vertical * vertical / (1. + dot(ray, ray));
		float glow = closeUp * (0.5 + 0.5 / (1. + 6. * latitude2));
		ground += glow * vec3(${skyGlow.map(n => number(n / 255)).join(", ")});
	}
	float light = backdrop ? texture(distant, vec2(uv.x, 1. - uv.y)).r : 0.;
	if (rim == 0.) ground += light * vec3(${distantColor.map(n => number(n / 255)).join(", ")});
	if (sums.r <= 0. || closeUp >= 1.) {
		color = vec4(ground, 1.);
		return;
	}
	float amount = potential ? mix(sums.a, sums.r, ${number(scannedLight)}) : sums.r;
	float tone = min(1., log(1. + amount * gain) / ${number(Math.log1p(toneRange))});
	float coverage = mix(1., light * smoothstep(0., ${number(rimTone)}, tone), rim);
	tone = mix(tone, pow(tone, ${number(spaceGamma / toneGamma)}), boost);
	float t = pow(tone, ${number(toneGamma)});
	vec3 hue = shade(t);
	float alpha;
	if (realistic) {
		alpha = ${number(hazeOpacity)} * smoothstep(0., 0.15, t) * mix(1., ${number(hazeGlow[1])}, lift) * coverage;
	} else {
		float dim = mix(1., ${number(cloudFloor)}, clamp(sums.g / sums.r, 0., 1.));
		alpha = smoothstep(0., 0.1, t) * dim;
		if (hued) {
			hue = ${rgb(unknownColor)};
			if (sums.b > 0.) hue = mix(hue, shade(sums.a / sums.b), min(1., sums.b / sums.r));
			alpha *= 0.5 + 0.5 * t;
		}
	}
	color = vec4(mix(ground, hue, alpha * exposure * (1. - closeUp)), 1.);
}`;

const ramp = (stops: readonly string[]) =>
	new Float32Array(stops.flatMap(hex => [1, 3, 5].map(i => parseInt(hex.slice(i, i + 2), 16) / 255)));
const disk = ramp(diskStops), density = ramp(densityStops), age = ramp(ageStops), share = ramp(shareStops);
const isHued = (mode: Frame["mode"]) => mode !== "realistic" && mode !== "density";

// Leaf systems precede cells so the two groups can use different point counts.
export const instanceStride = 12;
const zero = { x: 0, y: 0, z: 0 };
export function packInstances(frame: Frame, buffer: Float32Array, origin: Vec3 = zero) {
	const bits = new Uint32Array(buffer.buffer, buffer.byteOffset, buffer.length);
	let cell = frame.count - frame.cells, leaf = 0;
	const hued = isHued(frame.mode), potential = frame.mode === "potential";
	const lights = frame.lights.size ? frame.lights : undefined;
	for (let s = 0; s < frame.sources.length; s++) {
		const source = frame.sources[s];
		const cells = source.kind === "cells";
		for (let i = frame.start[s]; i < frame.end[s]; i++) {
			const o = (cells ? cell++ : leaf++) * instanceStride;
			const light = lights?.get(i);
			buffer[o] = frame.x[i] - origin.x;
			buffer[o + 1] = frame.y[i] - origin.y;
			buffer[o + 2] = frame.z[i] - origin.z;
			buffer[o + 3] = frame.size[i];
			buffer[o + 4] = frame.crowd[i];
			buffer[o + 5] = frame.spread[i];
			buffer[o + 6] = cells ? frame.c0[i] : -(s + 1);
			buffer[o + 7] = light?.radius ?? (potential ? itemRadius(frame.mode, frame.c2[i]) : 1);
			bits[o + 8] = hued ? itemColor(frame.mode, frame.c1[i], frame.c2[i])
				: light?.pixel ?? (!cells && source.tile.systemFlags[frame.record[i]] & 2 ? populatedPixel : starPixel);
			buffer[o + 10] = hued ? frame.c1[i] : 0;
			buffer[o + 11] = hued ? frame.c2[i] : 0;
			bits[o + 9] = frame.seeds[s] ^ Math.imul(frame.record[i] + 1, 0x9e3779b1);
		}
	}
}

/** One instance per occupied root cell, independent of the current tile selection. */
export function packDust(root: CellLayer) {
	const data = new Float32Array(root.count * instanceStride);
	const bits = new Uint32Array(data.buffer);
	for (let i = 0; i < root.count; i++) {
		const offset = i * instanceStride;
		data[offset] = root.originX + (root.cellX[i] + 0.5) * root.cellLy;
		data[offset + 1] = root.meanY[i];
		data[offset + 2] = root.originZ + (root.cellZ[i] + 0.5) * root.cellLy;
		data[offset + 3] = root.cellLy;
		data[offset + 4] = 1;
		data[offset + 5] = root.stdY[i];
		data[offset + 6] = root.systems[i];
		bits[offset + 9] = Math.imul(1 + root.cellZ[i] * root.width + root.cellX[i], 0x9e3779b1);
	}
	return data;
}

export function createGalaxyGL(canvas: HTMLCanvasElement) {
	const gl = canvas.getContext("webgl2", { alpha: false, antialias: false, depth: false, stencil: false });
	if (!gl || !(gl.getExtension("EXT_color_buffer_float") || gl.getExtension("EXT_color_buffer_half_float"))) return;
	const programs: WebGLProgram[] = [];
	const createTarget = () => ({
		texture: gl.createTexture(), framebuffer: gl.createFramebuffer(), width: 0, height: 0, format: 0,
	});
	const full = createTarget(), motion = createTarget();
	const buffer = gl.createBuffer();
	const dustBuffer = gl.createBuffer();
	const sky = new DistantLight();
	const distant = gl.createTexture();
	const dispose = () => {
		for (const program of programs) gl.deleteProgram(program);
		for (const target of [full, motion]) {
			gl.deleteFramebuffer(target.framebuffer);
			gl.deleteTexture(target.texture);
		}
		gl.deleteBuffer(buffer);
		gl.deleteBuffer(dustBuffer);
		gl.deleteTexture(distant);
	};
	const link = (vertex: string, fragment: string) => {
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
		if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
			const logs = gl.getAttachedShaders(program)?.map(shader => gl.getShaderInfoLog(shader));
			throw new Error(`Explorer shader: ${logs?.join(" ")} ${gl.getProgramInfoLog(program)}`);
		}
		const uniforms = new Map<string, WebGLUniformLocation | null>();
		return {
			use: () => gl.useProgram(program),
			uniform: (name: string) => {
				if (!uniforms.has(name)) uniforms.set(name, gl.getUniformLocation(program, name));
				return uniforms.get(name) ?? null;
			},
		};
	};
	try {
		if (!full.texture || !full.framebuffer || !motion.texture || !motion.framebuffer || !buffer || !dustBuffer || !distant)
			throw new Error("WebGL allocation failed");
		// Tile fades temporarily bind both units 0 and 1.
		gl.activeTexture(gl.TEXTURE2);
		gl.bindTexture(gl.TEXTURE_2D, distant);
		gl.texStorage2D(gl.TEXTURE_2D, 1, gl.R8, sky.width, sky.height);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
		gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
		gl.activeTexture(gl.TEXTURE0);
		let texture = full.texture;
		const cloud = link(cloudVertex, cloudFragment), stars = link(starVertex, starFragment), screen = link(screenVertex, screenFragment);
		const dust = link(dustVertex, starFragment);
		const fade = link(screenVertex, fadeFragment);
		// Keep the completed colors on the GPU. WebGL discards the default
		// framebuffer between paints, so snapshot it in the same task.
		const tileImages = (): TileImages | undefined => {
			const { width, height } = canvas;
			const maps = [gl.createTexture(), gl.createTexture()];
			const release = () => maps.forEach(map => gl.deleteTexture(map));
			if (!maps[0] || !maps[1]) {
				release();
				return;
			}
			for (const map of maps) {
				gl.bindTexture(gl.TEXTURE_2D, map);
				// The context has alpha:false. WebGL requires a compatible
				// RGB destination when copying from the default framebuffer.
				gl.texStorage2D(gl.TEXTURE_2D, 1, gl.RGB8, width, height);
				gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.NEAREST);
				gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.NEAREST);
			}
			gl.bindTexture(gl.TEXTURE_2D, texture);
			return {
				save(slot) {
					gl.bindTexture(gl.TEXTURE_2D, maps[slot]);
					gl.copyTexSubImage2D(gl.TEXTURE_2D, 0, 0, 0, 0, 0, width, height);
					gl.bindTexture(gl.TEXTURE_2D, texture);
				},
				mix(share) {
					gl.disable(gl.BLEND);
					fade.use();
					gl.uniform1f(fade.uniform("share"), share);
					gl.uniform1i(fade.uniform("nextMap"), 1);
					gl.activeTexture(gl.TEXTURE1);
					gl.bindTexture(gl.TEXTURE_2D, maps[1]);
					gl.activeTexture(gl.TEXTURE0);
					gl.bindTexture(gl.TEXTURE_2D, maps[0]);
					gl.drawArrays(gl.TRIANGLES, 0, 3);
					gl.bindTexture(gl.TEXTURE_2D, texture);
				},
				dispose: release,
			};
		};
		const bind = (instances: WebGLBuffer, start = 0) => {
			const offset = start * instanceStride * 4;
			gl.bindBuffer(gl.ARRAY_BUFFER, instances);
			gl.vertexAttribPointer(0, 4, gl.FLOAT, false, instanceStride * 4, offset);
			gl.vertexAttribPointer(1, 4, gl.FLOAT, false, instanceStride * 4, offset + 16);
			gl.vertexAttribPointer(2, 4, gl.UNSIGNED_BYTE, true, instanceStride * 4, offset + 32);
			gl.vertexAttribIPointer(3, 1, gl.UNSIGNED_INT, instanceStride * 4, offset + 36);
			gl.vertexAttribPointer(4, 2, gl.FLOAT, false, instanceStride * 4, offset + 40);
		};
		for (let i = 0; i < 5; i++) {
			gl.enableVertexAttribArray(i);
			gl.vertexAttribDivisor(i, 1);
		}
		// Checking completeness can wait for all earlier GPU work. Prepare
		// both 3D resolutions on resize so first motion never pays that cost.
		const prepare = (target: typeof full, width: number, height: number, format: number) => {
			if (target.width === width && target.height === height && target.format === format) return true;
			gl.bindFramebuffer(gl.FRAMEBUFFER, target.framebuffer);
			gl.bindTexture(gl.TEXTURE_2D, target.texture);
			if (!target.format) {
				gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
				gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
				gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
				gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);
				gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, target.texture, 0);
			}
			gl.texImage2D(gl.TEXTURE_2D, 0, format, width, height, 0, format === gl.R16F ? gl.RED : gl.RGBA, gl.HALF_FLOAT, null);
			if (gl.checkFramebufferStatus(gl.FRAMEBUFFER) !== gl.FRAMEBUFFER_COMPLETE) return false;
			Object.assign(target, { width, height, format });
			return true;
		};
		const visibility = new Float32Array(defaultBudgets.tiles);
		let uploaded: Frame["x"] | undefined, revision = -1;
		let data = new Float32Array();
		let origin = zero;
		let uploadedDust: CellLayer | undefined;
		const draw = (frame: Frame, camera: Camera, viewport: Viewport, dpr: number, root?: CellLayer, moving = false) => {
			if (gl.isContextLost()) return false;
			const size = deviceSize(viewport, dpr);
			const flat = camera.mode === "2d", real = frame.mode === "realistic";
			const hued = isHued(frame.mode), potential = frame.mode === "potential";
			const targetFormat = real ? gl.R16F : gl.RGBA16F;
			// Keep the projection, spacing and integrated weights in CSS pixels.
			// Rasterize flat and moving haze at half resolution. Stars remain sharp.
			if (canvas.width !== size.width || canvas.height !== size.height) {
				canvas.width = size.width;
				canvas.height = size.height;
			}
			const scale = flat && real ? 0.5 : 1;
			if (!prepare(full, Math.ceil(viewport.width * scale), Math.ceil(viewport.height * scale), targetFormat)) return false;
			if (real && !flat && !prepare(motion, Math.ceil(viewport.width / 2), Math.ceil(viewport.height / 2), gl.R16F)) return false;
			const target = moving && real && !flat ? motion : full;
			texture = target.texture!;
			gl.bindTexture(gl.TEXTURE_2D, texture);
			gl.bindFramebuffer(gl.FRAMEBUFFER, target.framebuffer);
			bind(buffer);
			// Keep nearby coordinates small before conversion to float32. A
			// high/low split in GLSL can be reassociated by Metal's optimizer.
			const center = camera.target;
			const rebase = Math.max(Math.abs(center.x - origin.x), Math.abs(center.y - origin.y), Math.abs(center.z - origin.z)) > 256;
			if (frame.x !== uploaded || frame.revision !== revision || rebase) {
				if (rebase) origin = { x: Math.round(center.x), y: Math.round(center.y), z: Math.round(center.z) };
				const length = frame.count * instanceStride;
				if (data.length < length) data = new Float32Array(Math.max(length, data.length * 2));
				packInstances(frame, data, origin);
				gl.bufferData(gl.ARRAY_BUFFER, data.subarray(0, length), gl.DYNAMIC_DRAW);
				uploaded = frame.x;
				revision = frame.revision;
			}
			const local = real && !flat ? localStarShare(camera.distance) : 1;
			for (let s = 0; s < frame.sources.length; s++) {
				const source = frame.sources[s];
				visibility[s] = source.kind === "points" ? (source.detail ?? 1) * local : 1;
			}
			const p = projection(camera, viewport);
			const close = flat ? 0 : closeness(camera.distance);
			const scene = ({ use, uniform }: typeof cloud, base = origin) => {
				use();
				const { right: r, up: u, forward: f, eye } = p;
				gl.uniformMatrix3fv(uniform("basis"), false, [r.x, u.x, f.x, r.y, u.y, f.y, r.z, u.z, f.z]);
				gl.uniform3f(uniform("eye"), eye.x - base.x, eye.y - base.y, eye.z - base.z);
				gl.uniform2f(uniform("viewport"), viewport.width, viewport.height);
				gl.uniform1f(uniform("focal"), p.focal);
				gl.uniform1f(uniform("localShare"), local);
				gl.uniform1f(uniform("nearLy"), p.near);
				gl.uniform1fv(uniform("visibility[0]"), visibility);
				gl.uniform1f(uniform("farLy"), flat ? 0 : p.far);
				gl.uniform1f(uniform("distanceLy"), p.distance);
				gl.uniform1i(uniform("orthographic"), +flat);
				gl.uniform1i(uniform("realistic"), +real);
			};
			gl.viewport(0, 0, target.width, target.height);
			gl.clear(gl.COLOR_BUFFER_BIT);
			const leaves = frame.count - frame.cells;
			if (close < 1 && frame.count) {
				scene(cloud);
				gl.blendFunc(gl.ONE, gl.ONE);
				gl.enable(gl.BLEND);
				const split = real && !flat && !frame.measured && frame.cells > 0;
				gl.uniform1i(cloud.uniform("splitCells"), +split);
				if (split) {
					if (leaves) gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, leaves);
					bind(buffer, leaves);
					for (let i = 0; i < 5; i++) gl.vertexAttribDivisor(i, 3);
					gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, 3 * frame.cells);
					for (let i = 0; i < 5; i++) gl.vertexAttribDivisor(i, 1);
					bind(buffer);
				} else gl.drawArraysInstanced(gl.TRIANGLE_STRIP, 0, 4, frame.count);
			}
			gl.bindFramebuffer(gl.FRAMEBUFFER, null);
			gl.viewport(0, 0, size.width, size.height);
			gl.disable(gl.BLEND);
			screen.use();
			const backdrop = real && !flat && !!root && sky.project(root, p);
			if (backdrop) {
				gl.activeTexture(gl.TEXTURE2);
				gl.texSubImage2D(gl.TEXTURE_2D, 0, 0, 0, sky.width, sky.height, gl.RED, gl.UNSIGNED_BYTE, sky.pixels);
				gl.activeTexture(gl.TEXTURE0);
			}
			gl.uniform1i(screen.uniform("distant"), 2);
			gl.uniform1i(screen.uniform("backdrop"), +backdrop);
			gl.uniform1f(screen.uniform("rim"), backdrop ? sky.rim : 0);
			gl.uniform1f(screen.uniform("boost"), real && !flat ? grazing(camera.pitch) : 0);
			gl.uniform1f(screen.uniform("exposure"), cloudExposure(p, real, camera.pitch));
			gl.uniform3fv(screen.uniform("ramp[0]"), real ? disk : potential ? share : hued ? age : density);
			gl.uniform1i(screen.uniform("realistic"), +real);
			gl.uniform1i(screen.uniform("hued"), +hued);
			gl.uniform1i(screen.uniform("potential"), +potential);
			const lift = hazeLift(camera.distance);
			gl.uniform1f(screen.uniform("lift"), lift);
			gl.uniform1f(screen.uniform("gain"), toneRange / (real ? hazeLimit(lift, flat ? 90 : camera.pitch) : brightDensity));
			gl.uniform1f(screen.uniform("closeUp"), close);
			if (real && close > 0) gl.uniform4f(screen.uniform("sky"), p.tanX, p.tanY, p.forward.y, p.up.y);
			gl.drawArrays(gl.TRIANGLES, 0, 3);
			if (leaves || (flat && frame.cells)) {
				scene(stars);
				const luminous = real;
				gl.uniform1i(stars.uniform("luminous"), +luminous);
				gl.uniform1i(stars.uniform("diffraction"), +!flat);
				if (luminous) gl.blendFunc(gl.ONE, gl.ONE);
				else gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
				gl.uniform1f(stars.uniform("dpr"), dpr);
				gl.uniform1f(stars.uniform("closeUp"), close);
				gl.enable(gl.BLEND);
				if (leaves) gl.drawArraysInstanced(gl.POINTS, 0, 1, leaves);
				if (flat && frame.cells) {
					bind(buffer, leaves);
					gl.drawArraysInstanced(gl.POINTS, 0, maxCellStars, frame.cells);
				}
			}
			if (real && root && (!flat || !root.heights) && camera.distance > 3000) {
				bind(dustBuffer);
				if (root !== uploadedDust) {
					gl.bufferData(gl.ARRAY_BUFFER, packDust(root), gl.STATIC_DRAW);
					uploadedDust = root;
				}
				scene(dust, zero);
				gl.uniform1i(dust.uniform("luminous"), 1);
				gl.uniform1f(dust.uniform("lift"), lift);
				gl.uniform1f(dust.uniform("dpr"), dpr);
				gl.uniform2f(dust.uniform("heights"), frame.minY, frame.maxY);
				gl.enable(gl.BLEND);
				gl.drawArraysInstanced(gl.POINTS, 0, 16, root.count);
			}
			return true;
		};
		return { draw, dispose, tileImages };
	} catch (error) {
		dispose();
		console.warn(error);
	}
}
