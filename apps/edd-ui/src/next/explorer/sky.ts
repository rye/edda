// Distant, unresolved light for the 3D sky. This never adds a system to
// the frame or changes what can be picked. The root survives refinement.
import { drawFadeFrom, type Projection } from "./camera";
import type { CellLayer } from "./layers";

const smooth = (t: number) => t <= 0 ? 0 : t >= 1 ? 1 : t * t * (3 - 2 * t);

// Once the entire disc fits within the draw range the same texture
// can describe its outline. Ease this in well above regional scales.
const rimStrength = (distance: number) => smooth((distance - 14_000) / 31_000);
const rimWidth = 2.2; // standard deviation in root cells

/** Project the root's vertical distributions into a small screen texture.
 * Its size and work are independent of device resolution and leaf count.
 * Rows run from the top of the view down. */
export class DistantLight {
	readonly width = 192;
	readonly height = 108;
	readonly pixels = new Uint8Array(this.width * this.height);
	private readonly sums = new Float32Array(this.pixels.length);
	private readonly columns = new Float32Array(this.width);
	/** Zero for additive distant light, positive for the wide-view opacity mask. */
	rim = 0;

	project(root: CellLayer, p: Projection) {
		// Small catalogues may cover less than one smoothing footprint.
		// In that case there is no disc to taper.
		this.rim = rimStrength(p.distance) * smooth(root.count / (2 * Math.PI * rimWidth ** 2));
		const wide = this.rim > 0;
		const { width, height, sums, pixels } = this;
		const fx = width / (2 * p.tanX), fy = height / (2 * p.tanY);
		const edge = root.cellLy;
		sums.fill(0);
		let total = 0;
		for (let i = 0; i < root.count; i++) total += root.systems[i];
		if (!total) return false;
		let visible = false;
		for (let i = 0; i < root.count; i++) {
			const x = root.originX + (root.cellX[i] + 0.5) * edge - p.eye.x;
			const y = root.meanY[i] - p.eye.y;
			const z = root.originZ + (root.cellZ[i] + 0.5) * edge - p.eye.z;
			const depth = x * p.forward.x + y * p.forward.y + z * p.forward.z;
			// The root is much too coarse to represent the foreground.
			if (depth <= edge) continue;
			let fade = 1;
			if (!wide) {
				const range = Math.sqrt(x*x + y*y + z*z);
				fade = smooth(depth / edge - 1) * smooth((range / p.far - drawFadeFrom) / (1 - drawFadeFrom));
			}
			if (!fade) continue;
			const u = width / 2 + (x * p.right.x + z * p.right.z) * fx / depth;
			const v = height / 2 - (x * p.up.x + y * p.up.y + z * p.up.z) * fy / depth;
			// In wide views integrate the occupied area over several root
			// cells. Foreshortening depends on each sightline's inclination.
			const tilt = Math.abs(y / depth);
			const sx = Math.max(1, (wide ? rimWidth : 0.58) * edge * fx / depth);
			const vertical = Math.min(edge, root.stdY[i]) * p.up.y;
			const sy = wide ? Math.max(0.7, edge * fy / depth * Math.hypot(rimWidth * tilt, 0.48))
				: Math.max(1, Math.hypot(vertical, 0.58 * edge * p.forward.y) * fy / depth);
			const left = Math.max(0, Math.floor(u - 3 * sx)), right = Math.min(width, Math.ceil(u + 3 * sx));
			const top = Math.max(0, Math.floor(v - 3 * sy)), bottom = Math.min(height, Math.ceil(v + 3 * sy));
			if (left >= right || top >= bottom) continue;
			visible = true;
			// Normalize by the catalogue, never by the visible subset. Turning
			// away from the core must not cause a jump in exposure.
			// Saturate occupied cells so the bright core cannot extend the
			// outline. Isolated reports on the fringe contribute very little.
			// Keep a subpixel edge-on disc visible at maximum distance.
			const areaScale = Math.max(0.075, tilt, 0.085 * depth / (edge * fy));
			const strength = wide
				? Math.min(1, 4 * root.systems[i] * root.count / total) * areaScale / (2 * Math.PI)
				: fade * root.systems[i] / total;
			const weight = strength * fx * fy * (edge / depth) ** 2 / (sx * sy);
			for (let k = left; k < right; k++) this.columns[k] = Math.exp(-0.5 * ((k + 0.5 - u) / sx) ** 2);
			for (let j = top; j < bottom; j++) {
				const row = weight * Math.exp(-0.5 * ((j + 0.5 - v) / sy) ** 2);
				for (let k = left; k < right; k++) sums[j * width + k] += row * this.columns[k];
			}
		}
		if (visible) for (let i = 0; i < sums.length; i++) {
			const value = wide ? smooth((sums[i] - 0.32) / 0.65) : sums[i] / (0.09 + sums[i]);
			pixels[i] = Math.round(255 * value);
		}
		return visible;
	}

	/** Same bilinear filtering as the WebGL texture. */
	sample(u: number, v: number) {
		const { pixels, width, height } = this;
		const x = Math.max(0, Math.min(width - 1, u * width - 0.5));
		const y = Math.max(0, Math.min(height - 1, v * height - 0.5));
		const i = Math.min(width - 2, Math.floor(x)), j = Math.min(height - 2, Math.floor(y));
		const a = x - i, b = y - j, o = j * width + i;
		return ((pixels[o] * (1 - a) + pixels[o+1] * a) * (1 - b)
			+ (pixels[o+width] * (1 - a) + pixels[o+width+1] * a) * b) / 255;
	}
}
