/**
 * The shaders of the orrery, for WebGL2. Lengths are in units of the distance from the
 * eye to the middle of the view, so that they stay small numbers at any zoom.
 */
import { mostTowns } from "./lights";
import { surface } from "./looks";
import { stripLength } from "./profiles";

const header = `#version 300 es
precision highp float;
precision highp int;
`;

/** Puts points relative to the middle of the view on the screen. */
const camera = `
uniform vec3 right, up, forward;
uniform vec4 lens; // focal lengths and the middle of the view, in clip coordinates
uniform vec2 screen; // CSS pixels
vec3 toView(vec3 p) { return vec3(dot(p, right), dot(p, up), dot(p, forward) + 1.); }
vec4 toClip(vec3 v) { return vec4(v.x * lens.x + v.z * lens.z, v.y * lens.y + v.z * lens.w, 0., v.z); }
`;
/** Depth on a logarithmic scale, because a moon can be a billion times closer than another star. */
const depth = `
float depthOf(float z) { return clamp(log2(max(z, 1e-4) * 1e4) / 32., 0., 1.); }
`;

const noise = `
uint mixBits(uvec3 p) {
	p *= uvec3(1597334673u, 3812015801u, 2798796415u);
	uint h = (p.x ^ p.y ^ p.z) * 1597334673u;
	h = (h ^ (h >> 15)) * 0x2c1b3c6du;
	return h ^ (h >> 13);
}
vec3 random3(ivec3 cell) {
	uint h = mixBits(uvec3(cell + 32768));
	return vec3(h & 1023u, (h >> 10) & 1023u, (h >> 20) & 1023u) / 1023.;
}
float corner(ivec3 cell, vec3 to) { return dot(random3(cell) * 2. - 1., to); }
float noise(vec3 x) {
	ivec3 i = ivec3(floor(x));
	vec3 f = fract(x), u = f*f*f*(f*(f*6. - 15.) + 10.);
	return mix(mix(mix(corner(i, f), corner(i + ivec3(1,0,0), f - vec3(1,0,0)), u.x),
			mix(corner(i + ivec3(0,1,0), f - vec3(0,1,0)), corner(i + ivec3(1,1,0), f - vec3(1,1,0)), u.x), u.y),
		mix(mix(corner(i + ivec3(0,0,1), f - vec3(0,0,1)), corner(i + ivec3(1,0,1), f - vec3(1,0,1)), u.x),
			mix(corner(i + ivec3(0,1,1), f - vec3(0,1,1)), corner(i + ivec3(1,1,1), f - vec3(1,1,1)), u.x), u.y), u.z);
}
float clouds(vec3 x, int octaves) {
	float sum = 0., size = 0.62;
	for (int i = 0; i < octaves; i++) {
		sum += size * noise(x);
		x = x.yzx * 2.03 + 17.3;
		size *= 0.52;
	}
	return sum;
}
`;

/** The bands of giants and the strands of rings, one in each layer. `across` is how much of a strip a pixel takes. */
const strip = `
uniform mediump sampler2DArray strips;
vec4 stripAt(float at, float layer, float across) { return textureLod(strips, vec3(at, 0.5, layer), log2(max(across * ${stripLength}., 1.))); }
`;

export const screenVertex = header + `
out vec2 at;
void main() {
	at = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2);
	gl_Position = vec4(at * 2. - 1., 0., 1.);
}`;

/** One side of the sky: a faint haze, computed once. */
export const hazeFragment = header + noise + `
in vec2 at;
uniform int side;
out vec4 color;
void main() {
	vec2 p = at * 2. - 1.;
	vec3 ray = normalize(side == 0 ? vec3(1., -p.y, -p.x) : side == 1 ? vec3(-1., -p.y, p.x) : side == 2 ? vec3(p.x, 1., p.y)
		: side == 3 ? vec3(p.x, -1., -p.y) : side == 4 ? vec3(p.x, -p.y, 1.) : vec3(-p.x, -p.y, -1.));
	// A band across the sky, torn by dark lanes.
	vec3 axis = normalize(vec3(0.32, -0.55, 0.77));
	float latitude = dot(ray, axis) + 0.22 * clouds(ray * 1.7 + 4., 3);
	float band = exp(-9. * latitude * latitude);
	float cloud = 0.5 + 0.9 * clouds(ray * 2.6 + 11., 5);
	float lane = smoothstep(-0.12, 0.3, clouds(ray * 3.4 + 40., 5));
	float ember = pow(clamp(0.5 + clouds(ray * 1.3 + 70., 4), 0., 1.), 3.);
	vec3 haze = vec3(0.19, 0.125, 0.085) * band * cloud * mix(0.25, 1., lane)
		+ vec3(0.15, 0.045, 0.02) * ember * (0.25 + band) + vec3(0.02, 0.038, 0.062) * smoothstep(0.1, 0.8, cloud) * (1.1 - band);
	color = vec4(max(haze, 0.), 1.);
}`;

export const skyVertex = header + camera + `
out vec3 ray;
void main() {
	vec2 at = vec2((gl_VertexID << 1) & 2, gl_VertexID & 2) * 2. - 1.;
	ray = forward + right * (at.x - lens.z) / lens.x + up * (at.y - lens.w) / lens.y;
	gl_Position = vec4(at, 0., 1.);
}`;
export const skyFragment = header + `
in vec3 ray;
uniform samplerCube haze;
uniform float share;
out vec4 color;
void main() {
	vec3 ground = vec3(0.022, 0.019, 0.019);
	color = vec4(ground + texture(haze, ray).rgb, 1.) * share;
}`;

/** Far stars. They stand still, whatever the camera does but turn. */
export const farStarVertex = header + camera + `
layout(location=0) in vec4 star; // direction and brightness
uniform float share, ratio;
flat out vec3 light;
void main() {
	vec3 v = vec3(dot(star.xyz, right), dot(star.xyz, up), dot(star.xyz, forward));
	gl_Position = v.z > 0.01 ? toClip(v) : vec4(2., 2., 2., 1.);
	float warm = fract(star.w * 977.);
	gl_PointSize = (1.9 + 2.2 * star.w * star.w * star.w) * ratio;
	light = mix(vec3(0.72, 0.84, 1.), vec3(1., 0.83, 0.66), warm) * (0.16 + 0.8 * star.w * star.w) * share;
}`;
export const pointFragment = header + `
flat in vec3 light;
out vec4 color;
void main() {
	vec2 p = gl_PointCoord * 2. - 1.;
	color = vec4(light * exp(-3. * dot(p, p)), 0.);
}`;

/** The plane of reference, as a grid. */
export const gridFragment = header + depth + `
in vec3 ray;
uniform vec3 forward, tint;
uniform float height; // of the plane over the middle of the view
uniform vec2 origin[2]; // of both grids, in their cells
uniform vec2 cell; // sizes
uniform vec2 weight;
uniform float reach, share;
out vec4 color;
float lines(vec2 p, float width) {
	vec2 w = fwidth(p) * width, d = abs(fract(p - 0.5) - 0.5);
	vec2 line = (1. - smoothstep(w * 0.25, w * 1.25, d)) * clamp(1. - 2.5 * w, 0., 1.);
	return max(line.x, line.y);
}
void main() {
	float along = (height + forward.z) / ray.z;
	vec3 hit = ray * along - forward;
	float far = length(hit.xy) / reach;
	float shine = lines(hit.xy / cell.x + origin[0], 1.) * weight.x + lines(hit.xy / cell.y + origin[1], 1.) * weight.y;
	// Edge-on the lines run together.
	shine *= exp(-3. * far) * smoothstep(0., 0.12, abs(normalize(ray).z)) * share;
	if (!(along > 0.) || shine < 0.002) discard;
	gl_FragDepth = depthOf(along);
	color = vec4(tint * shine, 0.);
}`;

/** The square that a sphere is drawn in. */
export const bodyVertex = header + camera + `
uniform vec3 center;
uniform float size, margin;
out vec2 at;
flat out vec3 toward, across, over;
flat out float away; // to the center, in radii
void main() {
	vec3 eye = center + forward;
	float d = length(eye);
	toward = eye / d;
	across = normalize(cross(toward, abs(toward.z) > 0.98 ? vec3(0., 1., 0.) : vec3(0., 0., 1.)));
	over = cross(across, toward);
	away = max(d / size, 1.0005);
	float edge = away / sqrt(away * away - 1.) * margin;
	at = (vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.) * edge;
	gl_Position = toClip(toView(center + (across * at.x + over * at.y) * size));
}`;

/**
 * A sphere with a surface that is computed from its look. The point of the sphere is
 * found from the way the view passes its center, which is exact both for one that
 * fills the view and for a speck.
 */
export const mostStorms = 4;
/** Which program draws a surface. One for all would keep the graphics card busy for so long that the page stops. */
export const drawnBy = (kind: number) => kind === surface.rock || kind === surface.ice ? 1 : kind === surface.land || kind === surface.water ? 2 : 0;
export const bodyFragments = [0, 1, 2].map(program => header + depth + noise + strip + `
// What this program draws. The browser leaves out the rest.
const bool glowing = ${program === 0}, bare = ${program === 1}, living = ${program === 2};
in vec2 at;
flat in vec3 toward, across, over;
flat in float away;
uniform vec3 forward, center, light, shine, pole;
uniform vec3 base, second, detail, air, speck;
uniform vec4 haze, wisps; // the air: its color and how much it hides, and its other color and how torn it is
uniform vec4 fresh, heat; // what volcanoes bring up and how much, and the light of hot ground
uniform float size, pixels, seed, rough, layer, glow, dense, young, share;
uniform vec4 world; // how high its sea is, from where there is ice, how dry it is, and its clouds
uniform float lean;
uniform sampler2D chart; // of Earth
uniform int kind, way;
uniform vec4 rings[4]; // from, to, layer
uniform int ringCount;
uniform vec4 storms[${mostStorms}]; // the sine of its latitude, longitude, and size
uniform vec3 eyes[${mostStorms}], edges[${mostStorms}]; // their colors
uniform int stormCount;
uniform vec4 towns[${mostTowns}]; // where they are and how far they reach
uniform int townCount;
uniform float spread; // how much of the land is lit
out vec4 color;

/** Noise and, in xyz, how steep it is in each direction. */
vec4 leaning(ivec3 cell, vec3 to) { vec3 way = random3(cell) * 2. - 1.; return vec4(way, dot(way, to)); }
vec4 slopes(vec3 x) {
	ivec3 i = ivec3(floor(x));
	vec3 f = fract(x), u = f*f*f*(f*(f*6. - 15.) + 10.), du = 30.*f*f*(f*(f - 2.) + 1.);
	vec4 a = leaning(i, f), b = leaning(i + ivec3(1,0,0), f - vec3(1,0,0)), c = leaning(i + ivec3(0,1,0), f - vec3(0,1,0)), d = leaning(i + ivec3(1,1,0), f - vec3(1,1,0));
	vec4 e = leaning(i + ivec3(0,0,1), f - vec3(0,0,1)), g = leaning(i + ivec3(1,0,1), f - vec3(1,0,1)), h = leaning(i + ivec3(0,1,1), f - vec3(0,1,1)), k = leaning(i + ivec3(1), f - 1.);
	vec4 ab = mix(a, b, u.x), cd = mix(c, d, u.x), eg = mix(e, g, u.x), hk = mix(h, k, u.x), low = mix(ab, cd, u.y), high = mix(eg, hk, u.y);
	return mix(low, high, u.z) + vec4(du * vec3(mix(mix(b.w - a.w, d.w - c.w, u.y), mix(g.w - e.w, k.w - h.w, u.y), u.z), mix(cd.w - ab.w, hk.w - eg.w, u.z), high.w - low.w), 0.);
}
/** Clouds without what is smaller than a few pixels, which would only be noise there. In xyz how steep they are. */
vec4 hills(vec3 x, float across) {
	vec4 sum = vec4(0.);
	float size = 0.62, steep = 0.62;
	for (int i = 0; i < 8; i++) {
		float part = smoothstep(2.5, 6., across);
		if (part <= 0.) break;
		vec4 one = slopes(x);
		// Each is turned against the one before.
		sum += part * vec4(steep * (i % 3 == 0 ? one.xyz : i % 3 == 1 ? one.zxy : one.yzx), size * one.w);
		x = x.yzx * 2.03 + 17.3;
		size *= 0.52;
		steep *= 0.52 * 2.03;
		across /= 2.03;
	}
	return sum;
}
// Bowls with a rim, of which each cell of a lattice has at most one. In xyz how steep they are.
vec4 craters(vec3 x, float pixel) {
	ivec3 i = ivec3(floor(x - 0.5));
	vec4 h = vec4(0.);
	for (int n = 0; n < 8; n++) {
		ivec3 cell = i + ivec3(n & 1, (n >> 1) & 1, n >> 2);
		vec3 r = random3(cell);
		float wide = 0.14 + 0.3 * r.x * r.x;
		vec3 to = x - vec3(cell) - 0.5 - (r.yzx - 0.5) * 0.4;
		float d = length(to) / wide;
		if (r.z < 0.35 + 0.65 * young || d > 1.7) continue;
		float rim = 0.3 / 0.7 * exp(-9. * (d - 1.) * (d - 1.));
		// The slope turns around at the rim, which would shimmer if it took less than a pixel or two.
		float inside = clamp((1. - d) * wide / (2. * pixel) + 0.5, 0., 1.);
		if (inside > 0.) h += inside * vec4(2.3 * to / wide, wide * (1.15 * d*d - 0.85));
		if (inside < 1.) h += (1. - inside) * rim * vec4((18. * (1. - d) * (1.7 - d) - 1.) * to / (max(d, 1e-4) * wide), wide * (1.7 - d));
	}
	return h;
}
/** The ground of a world of rock, ice or metal: wide and small hills, bowls, and how steep it all is. */
vec3 relief(vec3 q, out vec3 steep) {
	vec4 wide = hills(q * 1.7, pixels / 1.7), small = hills(q * 5.3 + 30., pixels / 5.3), pits = vec4(0.);
	for (int i = 0; i < 4; i++) {
		float dense = i == 0 ? 2.3 : i == 1 ? 5.1 : i == 2 ? 11.7 : 27.;
		float part = smoothstep(5., 16., pixels / dense);
		if (part <= 0. || (i > 1 && young > 0.6)) break;
		pits += part * (i == 0 ? 1. : 0.9 - 0.1 * float(i)) * vec4(vec3(dense), 1.) * craters(q * dense + (i == 0 ? 0. : i == 1 ? 7. : i == 2 ? 3. : 1.), dense / pixels);
	}
	steep = 0.35 * 1.7 * wide.xyz + 0.22 * 5.3 * small.xyz + pits.xyz * rough;
	return vec3(wide.w, small.w, pits.w);
}
/**
 * Lines that wind over the ground, from 0 to 1 at their middle. The larger thin is, the thinner they are, but never
 * thinner than some pixels, or they would break into dots that flicker. Those that had to get wider are fainter for that.
 */
float cracks(vec3 x, int octaves, float thin) {
	float from = clouds(x, octaves), wide = max(1., 1.5 * fwidth(from) * thin), line = max(0., 1. - abs(from) * thin / wide);
	return line * line / wide;
}
/** Towns of all sizes, at most one in each cell of a lattice. */
float cities(vec3 x, float many, float across) {
	ivec3 i = ivec3(floor(x - 0.5));
	float sum = 0.;
	for (int n = 0; n < 8; n++) {
		ivec3 cell = i + ivec3(n & 1, (n >> 1) & 1, n >> 2);
		vec3 r = random3(cell + 90);
		if (r.z > many) continue;
		// One that is smaller than a pixel is as much darker as it is drawn larger.
		float wide = 0.05 + 0.11 * r.x * r.x * r.x, seen = max(wide, 0.9 / across), d = length(x - vec3(cell) - 0.5 - (r.yzx - 0.5) * 0.7) / seen;
		sum += exp(-2.2 * d * d) * (0.5 + 0.8 * r.y) * wide * wide / (seen * seen);
	}
	return sum;
}
vec3 toLinear(vec3 c) { return c * c * (0.305306011 * c + 0.682171111) + 0.012522878 * c; }

void main() {
	float a2 = away * away, w2 = dot(at, at);
	float h2 = w2 * a2 / (a2 + w2); // how far the ray passes the center, squared
	float h = sqrt(h2);
	float aa = 1. / max(pixels, 0.5);
	vec3 w = across * at.x + over * at.y;
	vec3 ray = normalize(toward * away + w);
	vec3 closest = (w * a2 - toward * away * w2) / (a2 + w2);
	float cover = clamp((1. - h) / aa + 0.5, 0., 1.);
	if (glowing && kind == ${surface.hole}) {
		// Nothing but the light that is bent around it.
		float ring = exp(-pow((h - 1.09) / 0.05, 2.)) * 1.7 + exp(-pow((h - 1.) / 0.35, 2.)) * step(1., h) * 0.5;
		float inside = 1. - smoothstep(1. - aa, 1. + aa, h);
		gl_FragDepth = depthOf(dot(center, forward) + 1. - size * inside);
		color = vec4(second * ring * (1. - inside) + mix(second, vec3(1.), 0.6) * exp(-pow((h - 1.09) / 0.03, 2.)) * (1. - inside), inside) * share;
		if (h > 2.6 && color.r < 0.004) discard;
		return;
	}
	bool halo = dot(air, air) > 0. && kind != ${surface.star};
	if (cover <= 0. && !halo) discard;
	vec3 n = normalize(closest - ray * sqrt(max(0., 1. - h2)));
	float facing = clamp(dot(n, -ray), 0., 1.);
	float z = dot(center + n * size, forward) + 1.;
	// The edge of a star lets its glow through, or it would be a dark line.
	gl_FragDepth = cover > 0. ? depthOf(kind == ${surface.star} && cover < 1. ? dot(center, forward) + 1. + size : z) : 1.;

	// The surface turns with the axis of the body.
	vec3 prime = normalize(cross(pole, abs(pole.x) < 0.9 ? vec3(1., 0., 0.) : vec3(0., 1., 0.)));
	vec3 s = vec3(dot(n, prime), dot(n, cross(pole, prime)), dot(n, pole));
	vec3 q = s + seed * 31.7;
	// Two ways along the surface, to see how steep it is.
	vec3 east = normalize(cross(n, abs(n.x) < 0.7 ? vec3(1., 0., 0.) : vec3(0., 1., 0.))), north = cross(n, east);
	vec3 side = cross(pole, prime);
	mat2x3 along = mat2x3(dot(east, prime), dot(east, side), dot(east, pole), dot(north, prime), dot(north, side), dot(north, pole));
	vec2 slope = vec2(0.);
	int octaves = pixels > 220. ? 7 : pixels > 70. ? 6 : pixels > 24. ? 4 : 2;

	if (glowing && kind == ${surface.star}) {
		// Boiling cells, threads between them, and a few dark spots. The edge is redder.
		float near = smoothstep(6., 24., pixels), large = smoothstep(24., 110., pixels);
		vec3 stir = q + 0.16 * vec3(clouds(q * 4., 3), clouds(q * 4. + 9., 3), clouds(q * 4. + 5., 3));
		float cells = noise(stir * 11.) + 0.6 * noise(stir * 27.) + (pixels > 160. ? 0.4 * noise(stir * 61.) : 0.);
		float threads = pow(1. - abs(clouds(stir * 3.4 + 2., 5)) * 1.6, 5.);
		float spots = smoothstep(0.3, 0.52, clouds(q * 2.6 + 9., 4));
		float most = max(base.r, max(base.g, base.b)), white = smoothstep(0.62, 0.84, min(base.r, min(base.g, base.b)) / most);
		vec3 pure = pow(base / most, vec3(1.7)) * most, deep = pure * pure * vec3(1., 0.66, 0.42);
		float heat = 0.62 + 0.55 * cells + 0.42 * threads - 0.75 * spots;
		vec3 c = mix(deep * 0.75, pure * 0.92, smoothstep(0.05, 0.7, heat));
		c = mix(c, mix(base, vec3(1.), 0.4), smoothstep(0.7, 1.35, heat));
		c *= mix(mix(vec3(0.95, 0.62, 0.45), vec3(0.62, 0.78, 1.), white), vec3(1.), pow(facing, 0.55));
		c = mix(mix(base, vec3(1.), 0.5) * 1.5, c * mix(mix(0.95, 0.8, large), 1., white) + white * 0.24 * heat, near);
		color = vec4(c * (0.7 + 0.3 * glow), 1.) * cover * share;
		return;
	}

	vec3 ground = vec3(0.);
	float gloss = 0., veil = 0., ember = 0., home = 0.;
	vec3 burning = vec3(0.), veiling = vec3(0.86, 0.89, 0.93);
	if (pixels < 5.) ground = mix(base, second, 0.4);
	else if (glowing && kind == ${surface.gas}) {
		// Ovals, around which the bands part.
		float level = s.z, inside = 0.;
		vec3 oval = vec3(0.);
		for (int i = 0; i < stormCount; i++) {
			vec4 storm = storms[i];
			vec2 way = vec2(cos(storm.y), sin(storm.y));
			vec2 d = vec2(dot(s.xy, vec2(-way.y, way.x)) / storm.z, (s.z - storm.x) / (storm.w * sqrt(1. - storm.x * storm.x)));
			float r2 = dot(d, d);
			if (r2 > 12. || dot(s.xy, way) < 0.) continue;
			float r = sqrt(r2);
			level = mix(storm.x, level, r2 < 1. ? 0. : 1. - exp(1.1 - 1.1 * r2));
			float part = 1. - smoothstep(0.86, 1.12, r);
			if (part <= 0.) continue;
			float turn = atan(d.y, d.x) + 5. * r;
			float swirl = pixels * storm.w > 6. ? noise(vec3(cos(turn), sin(turn), 0.) * 1.3 * r + vec3(3. * r, seed * 40., float(i) * 9.)) : 0.;
			oval = mix(oval, mix(eyes[i], edges[i], smoothstep(0.62, 1., r + 0.25 * swirl) * 0.8) * (1. + 0.45 * swirl * (1. - smoothstep(0.6, 0.95, r))), part);
			inside = max(inside, part);
		}
		float at = 0.5 * level + 0.5, across = 0.5 * aa;
		float torn = stripAt(at, layer, max(across, 0.03)).a;
		vec3 pull = vec3(0.);
		if (pixels > 14. && torn > 0.004) {
			// Clouds are long along a band, and curl where it is torn.
			pull = vec3(clouds(q * vec3(2.6, 2.6, 8.), min(octaves, 4)), clouds(q.yxz * vec3(5.5, 5.5, 17.) + 9., min(octaves, 4)), 0.);
			float curl = clouds(q * vec3(8., 8., 30.) + vec3(pull.yx * 3.4, 4. * pull.x), octaves - 1);
			at += 0.5 * torn * (0.045 * pull.x + 0.034 * pull.y + 0.03 * curl);
			vec3 other = stripAt(at + 0.055 * torn * (curl + 0.6 * pull.y), layer, across * 2.).rgb;
			ground = mix(stripAt(at, layer, across).rgb, other, clamp(torn * (0.35 + 1.6 * abs(curl)), 0., 0.85)) * (1. + (0.06 + 0.3 * torn) * curl + 0.12 * torn * pull.y);
		} else ground = stripAt(at, layer, across).rgb;
		// Bright clouds would be white in the light of a star.
		ground = mix(ground, oval, inside) * 0.8;
		ember = glow * smoothstep(-0.05, 0.4, noise(q * vec3(2.4, 2.4, 14.) + 2.2 * pull));
	} else if (living && haze.a < 0.995) {
		float sea = world.x, high, frost = 0., arid = 0., grain = noise(q * 17.);
		if (way == 5) {
			vec4 there = textureLod(chart, vec2(atan(s.y, s.x) / 6.2831853 + 0.5, asin(clamp(s.z, -1., 1.)) / 3.1415927 + 0.5), log2(max(80. * aa, 1.)));
			high = 0.62 * (there.r - 0.5) + sea + 0.34 * clouds(q * 13., octaves - 1);
			arid = 0.75 * there.g;
			frost = there.b;
		} else {
			// Bent, so that the coasts are not all alike.
			vec3 bent = q + 0.22 * vec3(noise(q * 1.3 + 4.), noise(q * 1.5 + 8.), noise(q * 1.4 + 2.));
			high = clouds(bent * (1.25 + 0.7 * fract(seed * 5.7)), octaves) - lean * s.z;
		}
		float land = smoothstep(sea, sea + 0.012 + 0.6 * aa, high), far = abs(s.z), inland = high - sea;
		float mild = clouds(q * 3.1 + 21., min(octaves, 4));
		// Deserts lie on both sides of the equator, and rain falls at it.
		if (way == 5) arid += 0.75 * mild + 0.35 * grain - 0.06;
		else arid = world.z * 1.15 - 0.2 + 1.1 * mild - 0.22 * smoothstep(0.1, 0.3, abs(far - 0.4)) + 0.2 * smoothstep(0., 0.25, far) + 0.25 * smoothstep(0., 0.3, inland);
		float cold = far + 0.16 * mild + 0.06 * grain - world.y, peaks = smoothstep(0.22, 0.5, inland + 0.3 * mild + 0.15 * grain);
		vec3 green = mix(second * (0.82 + 0.3 * smoothstep(0.1, 0.5, far)), vec3(0.42, 0.42, 0.34), smoothstep(-0.55, -0.1, cold) * 0.8);
		vec3 soil = mix(green, detail * (1. + 0.35 * mild), smoothstep(0.08, 0.52, arid));
		soil = mix(soil, soil * vec3(0.72, 0.68, 0.66), way == 5 ? 0. : peaks) * (0.92 + 0.32 * grain);
		ground = mix(base * mix(0.62, 1.05, smoothstep(-0.3, -0.04, inland)) + vec3(0.02, 0.08, 0.08) * smoothstep(-0.07, 0., inland), soil, land);
		// The sea freezes later than the land, and breaks into floes at the edge.
		float ice = smoothstep(-0.01, 0.05, max(cold - 0.05 * (1. - land), land * frost - 0.5));
		if (ice > 0.) {
			float split = land > 0.5 ? 0. : pow(cracks(q * 3.7 + 6., min(octaves, 5), 9.), 3.);
			ground = mix(ground, mix(vec3(0.9, 0.94, 0.97) * (0.96 + 0.12 * mild), mix(base, vec3(0.6, 0.74, 0.82), 0.6), 0.7 * split), ice);
		}
		gloss = (1. - land) * (1. - ice);
		// People live where it is green, and most of them near a coast.
		home = land * (1. - ice) * (1. - 0.65 * smoothstep(0.03, 0.26, inland)) * (1. - smoothstep(0.02, 0.34, arid)) * (1. - 0.7 * smoothstep(-0.25, 0., cold));
		if (world.w > 0.) {
			// Winds along the parallels, and storms that turn the other way on the other half of the world.
			vec3 drift = s;
			for (int i = 0; i < 7; i++) {
				vec3 r = random3(ivec3(i, int(seed * 8191.), 77));
				float at = 6.2831853 * r.x, up = (i % 2 == 0 ? 1. : -1.) * (0.3 + 0.5 * r.y), wide = 0.1 + 0.2 * r.z * r.z;
				vec3 eye = vec3(sqrt(1. - up * up) * vec2(cos(at), sin(at)), up);
				float d = 1. - dot(drift, eye);
				if (d > 3. * wide * wide) continue;
				float turn = sign(up) * 3. * exp(-2.4 * d / (wide * wide)) * (1. - d / (3. * wide * wide));
				drift = drift * cos(turn) + cross(eye, drift) * sin(turn) + eye * dot(eye, drift) * (1. - cos(turn));
			}
			drift = drift * vec3(1., 1., 1.9) + seed * 57.;
			drift += 0.3 * vec3(noise(drift * 1.9), noise(drift * 2.1 + 7.), 0.4 * noise(drift * 2. + 3.));
			float thick = clouds(drift * 1.9, min(octaves, 6)) + 0.1 - 0.1 * smoothstep(0., 0.22, far) - 0.12 * smoothstep(0.05, 0.35, abs(far - 0.78)) + 0.12 * smoothstep(0., 0.25, abs(far - 0.42));
			// Torn into small ones at the edges.
			float fluff = clouds(drift * vec3(9., 9., 8.), min(octaves - 1, 4));
			thick += 0.3 * fluff;
			float from = mix(0.46, -0.62, world.w);
			veil = smoothstep(from, from + 0.5, thick) * mix(0.86, 0.95, world.w) * clamp(0.9 + 0.7 * fluff, 0., 1.);
			veiling *= 0.8 + 0.7 * fluff + 0.25 * mild;
		}
		if (pixels > 20. && land > 0. && veil < 0.8) slope = 0.05 * 5.3 * land * (1. - 0.5 * ice) * (hills(q * 5.3, pixels / 5.3).xyz * along);
	} else if (glowing && kind == ${surface.cloud}) {
		vec3 pull = vec3(noise(q * 1.7), noise(q * 1.9 + 9.), noise(q * 1.8 + 5.));
		float a = clouds(q * vec3(2., 2., 3.) + 1.4 * pull, octaves);
		ground = mix(mix(detail, base, smoothstep(-0.45, 0.05, a)), second, smoothstep(0., 0.45, a));
		vec3 wider = vec3(2., 2., 3.);
		if (pixels > 20.) slope = 0.05 * (hills(q * wider + 1.4 * pull, pixels / 2.).xyz * wider * along);
	} else if (bare && haze.a < 0.995) {
		vec3 steep, here = relief(q, steep);
		float wide = here.x, small = here.y;
		ground = mix(base, second, smoothstep(-0.22, 0.34, wide + 0.4 * small));
		ground = mix(ground, detail, smoothstep(0.06, 0.42, small - 0.35 * wide) * 0.75);
		if (kind == ${surface.ice}) {
			float crack = 1. - abs(clouds(q * 2.6 + 3. + 0.5 * wide, octaves)) * 3.4;
			float hair = 1. - abs(noise(q * 9. + small)) * 5.;
			ground = mix(ground, detail, clamp(max(pow(max(crack, 0.), 6.), 0.6 * pow(max(hair, 0.), 5.)), 0., 1.) * 0.75);
			gloss = 0.25;
		}
		ground *= 1. + 0.5 * clamp(here.z * rough, -0.35, 0.4);
		if (way == 1) {
			// Wide cracks and a net of narrow ones, both only where the ground is active.
			vec3 bent = q + 0.12 * vec3(small, wide, -small);
			// A calm world has a few small places close to each other, so that every side of it has some. Heat adds larger ones.
			float calm = 1. - smoothstep(0.05, 0.35, fresh.a), quiet = 0.36 - 0.6 * min(fresh.a, 0.22), busy = 0.36 - 0.6 * fresh.a + 0.5 * calm;
			float few = smoothstep(quiet, quiet + 0.14, 1.22 * noise(q * 2.7 + 19.) + 0.25 * small);
			float open = max(few, smoothstep(busy, busy + 0.26, wide + 0.3 * small + 0.12));
			float line = cracks(bent * 2.3 + 5., min(octaves, 5), 17. - 5. * fresh.a);
			// Where it is wide it has a crust, which breaks into plates.
			line *= mix(1., 1. - 0.88 * smoothstep(0.02, 0.3, abs(noise(bent * 15.) + 0.5 * noise(bent * 33.))), smoothstep(0.3, 0.8, line));
			float net = cracks(bent * 6.1 + 11., min(octaves, 4), 15.);
			float melt = max(open * max(line, net * (0.14 + 0.26 * fresh.a)), few * net * (0.7 - 0.3 * fresh.a));
			ground *= 1. - 0.6 * open;
			burning = fresh.rgb * (0.012 * open * fresh.a + 1.1 * melt) + vec3(0.35, 0.2, 0.03) * melt * melt * melt;
		} else if (way == 2) {
			// A few places in a field of ash, brighter with an orange ring around some.
			vec3 x = q * 2.6 + 3. + 0.12 * vec3(small, wide, -small);
			ivec3 cell = ivec3(floor(x - 0.5));
			for (int n = 0; n < 8; n++) {
				ivec3 one = cell + ivec3(n & 1, (n >> 1) & 1, n >> 2);
				vec3 r = random3(one + 40);
				float d = length(x - vec3(one) - 0.5 - (r.yzx - 0.5) * 0.5) / (0.1 + 0.16 * r.x);
				if (r.z > 0.25 + 0.4 * fresh.a || d > 3.) continue;
				ground = mix(ground, detail, 0.55 * exp(-2.5 * (d - 1.7) * (d - 1.7)) * step(0.4, r.y));
				ground = mix(ground, vec3(0.1, 0.08, 0.07), 0.85 * (1. - smoothstep(0.5, 1.2, d)));
				// No smaller than a pixel or so, but fainter.
				float wider = max(1., 8. * aa / (0.1 + 0.16 * r.x));
				burning += fresh.rgb * 1.6 * exp(-14. * d * d / (wider * wider)) / (wider * wider);
			}
		} else if (way > 2) {
			// Fresh ice covers whole plains, or lies in streaks where it fell.
			float bright = way == 3 ? smoothstep(0.12 - 0.4 * fresh.a, 0.55 - 0.4 * fresh.a, small + 0.5 * wide)
				: max(cracks(q * vec3(3.4, 3.4, 1.1) + 0.35 * wide, min(octaves, 4), 3.2), smoothstep(0.62, 0.8, -s.z + 0.3 * small)) * (0.45 + 0.55 * fresh.a);
			ground = mix(ground * 0.8, fresh.rgb * (0.93 + 0.2 * small), 0.85 * bright);
		}
		// Low ground is hotter than what sticks out.
		if (heat.a > 0.) burning += heat.rgb * heat.a * mix(clamp(0.55 - 1.3 * small - 0.6 * wide, 0.08, 1.4), 1., heat.a * heat.a);
		// One with fewer pixels has no room for shades.
		if (pixels > 10.) slope = 0.22 * smoothstep(8., 60., pixels) * smoothstep(0.02, 0.25, facing) * (1. - haze.a) * (steep * along);
	}

	if (!glowing && haze.a > 0.) {
		// Clouds that the wind draws out, or an even haze.
		float torn = 0.;
		if (wisps.a > 0. && pixels > 5.) {
			vec3 drift = q * vec3(1.5, 1.5, 4.2);
			drift += 0.9 * vec3(noise(q * 1.9), noise(q * 2.2 + 7.), 0.6 * noise(q * 2.1 + 3.));
			torn = 2.2 * clouds(drift, min(octaves, 5)) * wisps.a;
		}
		vec3 sky = mix(haze.rgb, wisps.rgb, smoothstep(-0.25, 0.7, torn)) * (0.8 + 0.22 * torn);
		// There is more of it in the way near the edge.
		ground = mix(ground, sky, haze.a < 0.995 ? 1. - pow(1. - haze.a, 1. / max(facing, 0.3)) : 1.);
		gloss *= 1. - haze.a;
		veil *= 1. - haze.a;
	}
	vec3 normal = normalize(n - slope.x * east - slope.y * north);
	float sun = dot(normal, light), day = smoothstep(-0.06, 0.1, dot(n, light));
	float lit = max(sun, 0.) * day;
	if (dot(air, air) > 0.) lit = mix(lit, smoothstep(mix(-0.01, -0.36, dense), 1.05, dot(n, light)), mix(0.05, 0.8, dense));
	for (int i = 0; i < ringCount; i++) {
		float slope = dot(light, pole), t = -dot(n, pole) / slope;
		float r = (length(n + light * t) - rings[i].x) / (rings[i].y - rings[i].x);
		if (t > 0. && r > 0. && r < 1.) lit *= 1. - 0.9 * stripAt(r, rings[i].z, aa / max(abs(slope), 0.01) / (rings[i].y - rings[i].x)).a;
	}
	vec3 c = toLinear(ground);
	c = mix(c, veiling, veil);
	// A small one gets some light from the front too, or its dark side would be a hole in the picture.
	c *= shine * 1.2 * lit + mix(0.24, 0.008, smoothstep(12., 130., pixels)) * (0.35 + 0.65 * facing);
	if (gloss > 0.) {
		vec3 half_ = normalize(light - ray);
		c += shine * gloss * (1. - veil) * day * (0.45 * pow(max(dot(n, half_), 0.), 110.) + 0.05 * pow(max(dot(n, half_), 0.), 9.));
	}
	float rim = pow(1. - facing, mix(5.6, 1.6, dense));
	float dusk = smoothstep(-0.28, 0.5, dot(n, light));
	c += toLinear(air) * rim * dusk * mix(0.5, 1., dense) * (1. - 0.6 * haze.a);
	// The more air there is, the more it glows itself instead of the ground below it.
	c += mix(burning, heat.rgb * heat.a * 0.7 * (0.4 + 0.6 * facing), haze.a);
	float night = 1. - smoothstep(-0.16, 0.04, dot(n, light));
	if (!glowing && night > 0. && (townCount > 0 || spread > 0.)) {
		float lamps = 0.;
		if (living && spread > 0. && home > 0.) {
			// More people live in more and larger towns, with villages and roads between them.
			float busy = smoothstep(0.05, 0.7, home) * smoothstep(0.5 - 0.85 * spread, 0.8 - 0.7 * spread, noise(q * 3.7 + 60.) + 0.6 * noise(q * 9. + 20.) + 0.12);
			float dense = busy * smoothstep(-0.25, 0.5, noise(q * 21.) + 0.5 * noise(q * 47.));
			float bright = 0.05 + 1.9 * pow(spread, 4.);
			lamps = 1.1 * cities(q * 23., 0.5 * busy, pixels / 23.) + cities(q * 53., 0.9 * dense, pixels / 53.) + 1.4 * cities(q * 110., 1.5 * dense, pixels / 110.);
			lamps = (lamps + (0.05 + 0.1 * smoothstep(-0.2, 0.4, noise(q * 90.))) * dense * dense) * bright;
			// A few towns are easy to see even where only a million people live. Fewer people than that leave them faint.
			lamps += cities(q * 19. + 31., 0.21 * smoothstep(0.03, 0.3, home), pixels / 19.) * max(0., 0.62 * smoothstep(0.06, 0.18, spread) - bright);
		}
		vec3 eye = vec3(dot(ray, prime), dot(ray, side), dot(ray, pole)), middle = vec3(dot(toward, prime), dot(toward, side), dot(toward, pole));
		for (int i = 0; bare && i < townCount; i++) {
			// The body hides those behind its edge.
			if (dot(towns[i].xyz, middle) * -away < 1.) continue;
			// As far as the eye sees it, so that a port near the edge is no thinner than a pixel. One that is smaller fades.
			vec3 aside = s - towns[i].xyz;
			aside -= eye * dot(aside, eye);
			float wide = max(towns[i].w, 0.9 * aa), d2 = dot(aside, aside) / (wide * wide);
			if (d2 > 30.) continue;
			lamps += (2.2 * exp(-1.4 * d2) + 0.09 * exp(-0.2 * d2)) * towns[i].w * towns[i].w / (wide * wide) * (0.6 + 100. * towns[i].w);
		}
		c += lamps * night * (1. - 0.97 * veil) * (1. - haze.a) * mix(vec3(1., 0.42, 0.1), vec3(1., 0.72, 0.36), min(lamps, 1.)) * 0.9 * (0.4 + 0.6 * facing);
	}
	c += ember * toLinear(vec3(1., 0.36, 0.12)) * (0.5 + 0.5 * facing) * (1. - 0.7 * lit);
	c = pow(max(c, 0.), vec3(1. / 2.2));
	// A speck is a mark on the map and shows its color from any side.
	c = mix(c, speck, 0.8 * (1. - smoothstep(4., 20., pixels)));
	// Few pixels have no room for shades, so a bright one would only be white.
	c *= mix(0.74, 1., smoothstep(14., 90., pixels));
	vec4 surfaceColor = vec4(c, 1.) * cover;
	if (halo && h > 1. - aa) {
		float out_ = (h - 1.) / mix(0.02, 0.07, dense);
		float side = smoothstep(-0.35, 0.6, dot(normalize(closest), light));
		surfaceColor += vec4(air * exp(-2.6 * max(out_, 0.)) * side * mix(0.45, 0.95, dense) * smoothstep(10., 40., pixels), 0.) * (1. - cover);
	}
	color = surfaceColor * share;
	if (cover <= 0. && color.r + color.g + color.b < 0.003) discard;
}`);

/** Soft light around a star. */
export const glowVertex = header + camera + `
uniform vec3 center;
uniform float size; // pixels
out vec2 at;
flat out float z;
void main() {
	at = vec2(gl_VertexID & 1, gl_VertexID >> 1) * 2. - 1.;
	vec3 v = toView(center);
	z = v.z;
	gl_Position = toClip(v);
	gl_Position.xy += at * size * 2. / screen * v.z;
}`;
export const glowFragment = header + depth + noise + `
in vec2 at;
flat in float z;
uniform vec3 tint;
uniform float inner; // the star itself, as a part of the size
uniform float pixels, seed; // of the star
out vec4 color;
void main() {
	float r = length(at);
	if (r >= 1.) discard;
	float fall = 1. - max(r - inner * 0.86, 0.) / (1. - inner * 0.86);
	float shine = 0.8 * pow(fall, 10.) + 0.24 * pow(fall, 3.);
	vec3 light = tint * shine * fall;
	float near = smoothstep(26., 80., pixels), high = r / inner - 1.;
	if (near > 0. && high > -0.1) {
		// Streamers far out, and close to the edge a few arcs of fire.
		vec2 way = at / r;
		float stream = clouds(vec3(way * 2.6, seed * 40. + high * 0.35), 4) + 0.5 * noise(vec3(way * 9., seed * 9. + high * 0.8));
		light *= 1. + near * clamp(stream * 1.5, -0.55, 0.9) * smoothstep(0., 0.35, high);
		float place = smoothstep(0.12, 0.42, noise(vec3(way * 3.4, seed * 77.)));
		float tongue = 1. - abs(clouds(vec3(way * 11. * (1. - 0.3 * high), high * 7. + seed * 5.), 3)) * 2.6;
		light += near * place * pow(max(tongue, 0.), 3.) * exp(-22. * max(high, 0.)) * smoothstep(-0.06, 0.02, high) * pow(tint, vec3(0.8, 1.8, 2.6)) * 1.5;
	}
	gl_FragDepth = depthOf(z);
	color = vec4(light, 0.);
}`;

/**
 * An orbit, as a band along the ellipse. Points are measured from where the body is,
 * so they are exact there at any zoom, and there are more of them near it.
 */
export const orbitSegments = 384;
export const orbitVertex = header + camera + `
layout(location=0) in vec3 start; // the body, or periapsis if its place is unknown
layout(location=1) in vec3 toPeriapsis;
layout(location=2) in vec3 toSide;
layout(location=3) in vec4 phase; // cosine and sine of its anomaly, its direction or 0 if it has no trail, and 0 if its place is unknown
layout(location=4) in vec4 tint;
out float across;
out float wide, bright;
out float angle, z;
flat out vec4 light;
flat out float place;
void main() {
	float t = float(gl_VertexID >> 1) / ${orbitSegments / 2}. - 1.;
	float d = 3.14159265 * sign(t) * mix(abs(t), pow(abs(t), 2.4), phase.w);
	float s = sin(0.5 * d), less = -2. * s * s, side = sin(d);
	vec2 e = phase.xy;
	vec3 p = start + toPeriapsis * (e.x * less - e.y * side) + toSide * (e.y * less + e.x * side);
	float cd = 1. + less;
	vec2 now = vec2(e.x * cd - e.y * side, e.y * cd + e.x * side);
	vec3 along = toSide * now.x - toPeriapsis * now.y;
	vec3 v = toView(p), dv = vec3(dot(along, right), dot(along, up), dot(along, forward));
	vec4 clip = toClip(v);
	vec4 dc = toClip(dv);
	vec2 way = (dc.xy * clip.w - clip.xy * dc.w) * screen;
	float len = length(way);
	vec2 normal = len > 0. ? vec2(-way.y, way.x) / len : vec2(0.);
	float near = 1. / max(v.z, 0.02);
	wide = clamp(1.05 * sqrt(near), 0.62, 2.6) * (0.75 + 0.5 * tint.a);
	bright = clamp(pow(near, 1.25), 0.16, 1.55);
	// Brightest right behind the body, and faint ahead of it.
	float behind = fract(-phase.z * d / 6.2831853);
	// Without a trail, it is as bright all around as the others are on average.
	bright *= mix(1., phase.z == 0. ? 0.68 : mix(1.25, 0.36, pow(behind, 0.55)), phase.w);
	light = tint;
	place = phase.w;
	angle = d;
	z = v.z;
	across = (float(gl_VertexID & 1) * 2. - 1.) * (wide * 5. + 1.);
	clip.xy += normal * across * 2. / screen * max(v.z, 0.);
	gl_Position = clip;
}`;
export const orbitFragment = header + depth + `
in float across;
in float wide, bright;
in float angle, z;
flat in vec4 light;
flat in float place;
out vec4 color;
void main() {
	float x = abs(across) / wide;
	float core = exp(-x * x * 1.6), halo = exp(-x * 1.05) * 0.17;
	// Dashes for an orbit on which nobody knows the place of the body.
	float dash = mix(smoothstep(0.42, 0.5, abs(fract(angle * 11.4591559) - 0.5) + 0.2), 1., place);
	gl_FragDepth = depthOf(z);
	color = vec4((light.rgb * (core * 0.8 + halo) + vec3(0.16, 0.13, 0.08) * core * bright) * bright * light.a * dash, 0.);
}`;

export const ringSegments = 192;
export const ringVertex = header + camera + `
uniform vec3 center, prime, side;
uniform vec2 span; // of the ring, in radii of the body
uniform float size;
out vec3 from; // the body, in radii of it
out float at, z;
void main() {
	float angle = 6.2831853 * float(gl_VertexID >> 1) / ${ringSegments}.;
	// The middles of the edges must reach the circle too.
	float r = (gl_VertexID & 1) == 0 ? span.x : span.y / cos(3.14159265 / ${ringSegments}.);
	from = (prime * cos(angle) + side * sin(angle)) * r;
	at = (r - span.x) / (span.y - span.x);
	vec3 v = toView(center + from * size);
	z = v.z;
	gl_Position = toClip(v);
}`;
export const ringFragment = header + depth + noise + strip + `
in vec3 from;
in float at, z;
uniform vec3 light, pole, shine;
uniform vec2 span;
uniform float seed, layer, share;
out vec4 color;
void main() {
	float r = (length(from) - span.x) / (span.y - span.x), aa = fwidth(r);
	float there = smoothstep(0., aa * 1.5, r) * (1. - smoothstep(1. - aa * 1.5, 1., r));
	if (there <= 0.) discard;
	vec4 strand = stripAt(r, layer, aa);
	// From near, there are finer ones, but none finer than two pixels.
	float near = 1. - smoothstep(0.0004, 0.001, aa), nearer = 1. - smoothstep(0.00012, 0.0003, aa);
	if (near > 0.) strand.a *= 1. + near * 0.35 * noise(vec3(r * 420., seed * 57., 9.)) + (nearer > 0. ? nearer * 0.25 * noise(vec3(r * 1300., seed * 23., 5.)) : 0.);
	float along = dot(from, light), miss = sqrt(max(dot(from, from) - along * along, 0.));
	float sun = along > 0. ? 1. : smoothstep(0.97, 1.04, miss);
	float tilt = abs(dot(light, pole));
	vec3 c = strand.rgb * shine * (0.62 + 0.32 * sqrt(tilt)) * mix(0.07, 1., sun);
	float alpha = min(strand.a, 0.96) * there;
	gl_FragDepth = depthOf(z);
	color = vec4(c * alpha * 1.1, alpha) * share;
}`;

/** A belt of rocks around a star. */
export const beltRocks = 1_400;
export const beltVertex = header + camera + noise + `
uniform vec3 center, prime, side, pole, tint;
uniform vec2 span;
uniform float seed, ratio, share;
flat out vec3 light;
out float z;
void main() {
	vec3 r = random3(ivec3(gl_VertexID, int(seed * 1e4), 5)), more = random3(ivec3(gl_VertexID, 77, int(seed * 1e4)));
	float angle = 6.2831853 * (float(gl_VertexID) + r.x) / ${beltRocks}.;
	float spread = (r.y + r.z + more.x) / 3.;
	float wide = mix(span.x, span.y, spread);
	vec3 v = toView(center + (prime * cos(angle) + side * sin(angle)) * wide + pole * (more.y - 0.5) * (span.y - span.x) * 0.16);
	z = v.z;
	gl_Position = v.z > 1e-3 ? toClip(v) : vec4(2., 2., 2., 1.);
	float near = clamp(1. / v.z, 0.25, 2.);
	gl_PointSize = (1.3 + 1.5 * more.z * more.z) * sqrt(near) * ratio;
	light = tint * (0.16 + 0.5 * more.z) * near * share;
}`;
export const beltFragment = header + depth + `
flat in vec3 light;
in float z;
out vec4 color;
void main() {
	vec2 p = gl_PointCoord * 2. - 1.;
	gl_FragDepth = depthOf(z);
	color = vec4(light * exp(-2. * dot(p, p)), 0.);
}`;

/** Straight lines from bodies to the plane of reference, and the discs where they end. */
export const stalkVertex = header + camera + `
layout(location=0) in vec3 top;
layout(location=1) in vec4 foot; // and how much of it shows
out vec2 at;
out float z, share;
flat out float disc;
uniform float ratio;
void main() {
	disc = float(gl_InstanceID & 1);
	share = foot.w;
	vec2 corner = vec2(gl_VertexID & 1, gl_VertexID >> 1);
	vec3 a = toView(top), b = toView(foot.xyz);
	if (min(a.z, b.z) < 0.01) { gl_Position = vec4(2., 2., 2., 1.); return; }
	vec4 clip;
	if (disc > 0.5) {
		at = corner * 2. - 1.;
		// A disc of an even size on the screen that lies in the plane.
		vec3 p = foot.xyz + vec3(at, 0.) * 4.5 * b.z / (lens.y * screen.y * 0.5);
		vec3 v = toView(p);
		z = v.z;
		clip = toClip(v);
	} else {
		at = vec2(corner.x * 2. - 1., corner.y);
		vec4 from = toClip(a), to = toClip(b);
		clip = mix(from, to, corner.y);
		z = clip.w;
		vec2 way = (to.xy / to.w - from.xy / from.w) * screen;
		vec2 normal = length(way) > 0. ? normalize(vec2(-way.y, way.x)) : vec2(0.);
		clip.xy += normal * at.x * 2. * 2. / screen * clip.w;
	}
	gl_Position = clip;
}`;
export const stalkFragment = header + depth + `
in vec2 at;
in float z, share;
flat in float disc;
uniform vec3 tint;
out vec4 color;
void main() {
	float shine = disc > 0.5 ? (1. - smoothstep(0.75, 1., length(at))) * 0.75 : exp(-at.x * at.x * 7.) * 0.5;
	gl_FragDepth = depthOf(z);
	color = vec4(tint * shine * share, 0.);
}`;

/** Halves a picture. The first time it keeps only what is bright. */
export const downFragment = header + `
in vec2 at;
uniform sampler2D picture;
uniform vec2 texel;
uniform bool first;
out vec4 color;
void main() {
	vec3 sum = texture(picture, at).rgb * 4.;
	for (int i = 0; i < 4; i++) sum += texture(picture, at + texel * (vec2(i & 1, i >> 1) * 2. - 1.)).rgb;
	sum /= 8.;
	if (first) {
		float most = max(sum.r, max(sum.g, sum.b));
		sum *= smoothstep(0.35, 1.3, most);
		sum = min(sum, vec3(6.));
	}
	color = vec4(sum, 1.);
}`;
export const upFragment = header + `
in vec2 at;
uniform sampler2D picture;
uniform vec2 texel;
uniform float gain;
out vec4 color;
void main() {
	vec3 sum = vec3(0.);
	for (int y = -1; y <= 1; y++) for (int x = -1; x <= 1; x++)
		sum += texture(picture, at + texel * vec2(x, y)).rgb * float((2 - abs(x)) * (2 - abs(y)));
	color = vec4(sum / 16. * gain, 1.);
}`;
export const finalFragment = header + `
in vec2 at;
uniform sampler2D picture, bloom;
uniform float glare;
out vec4 color;
void main() {
	vec4 c = texture(picture, at);
	vec3 light = c.rgb + texture(bloom, at).rgb * glare;
	vec2 from = at - 0.5;
	light *= 1. - 0.5 * dot(from, from) * c.a;
	// Colors stay as they are up to a shoulder, and only the brightest are bent.
	light = mix(light, 0.72 + 0.28 * (1. - exp(-(light - 0.72) / 0.28)), step(0.72, light));
	// The haze is too faint for 8 bits without some noise.
	float grain = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
	light += (grain - 0.5) / 255. * c.a;
	// Nor are they enough to darken what is behind without steps, which is almost even.
	float behind = c.a * (1. - c.a) * 4.;
	color = vec4(light, clamp(c.a + (fract(grain * 7.31) - 0.5) * 0.05 * min(behind * 4., 1.), 0., 1.));
}`;
