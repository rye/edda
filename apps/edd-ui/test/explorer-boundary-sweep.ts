import type { Camera } from "../src/next/explorer/camera";
import { selectTiles } from "../src/next/explorer/select";
import { buildFrame, createFrame, frameSources, type Frame } from "../src/next/explorer/splat";
import { buildPyramid, type SyntheticSystem } from "./explorer-fixtures";

// A pair of equal fields meeting on a quadtree boundary. Distant records
// make the ancestor tiles expensive, even though the local stars fit.
function boundaryField(x: number, z: number, acrossZ: boolean) {
	const rows: SyntheticSystem[] = [];
	function add(across: number, along: number, y: number) {
		rows.push({
			x: x + (acrossZ ? along : across), z: z + (acrossZ ? across : along), y,
			address: BigInt(1 + rows.length), flags: 0, seenDay: 4700,
		});
	}
	for (const sign of [-1, 1]) {
		for (let a = 4; a < 40; a += 6) for (let b = -24; b <= 24; b += 6) add(sign * a, b, 0);
	}
	for (const sign of [-1, 1]) {
		for (let a = 32; a < 2048; a += 64) for (let b = 32; b < 2048; b += 64) {
			for (const y of [-960, -704, 704, 960]) add(sign * a, b - 512, y);
		}
	}
	const camera = (distance: number, turn: number, pitch: number): Camera => ({
		mode: "3d", target: { x, y: 0, z }, yaw: (360 + (acrossZ ? 90 : 0) + turn) % 360, pitch, distance,
	});
	return { ...buildPyramid(rows, { format: 2, leafCap: 96 }), camera };
}

export const boundaryView = { width: 400, height: 300 };

// Run the same pixel checks on CPU and WebGL. A total count or a global
// brightness average alone misses the two halves exchanging places.
export function boundarySweep(draw: (frame: Frame, camera: Camera) => Uint8Array | Uint8ClampedArray) {
	const frame = createFrame();
	const { width, height } = boundaryView;
	let limited = 0, frames = 0, maxJump = 0;
	for (const [x, z, acrossZ] of [[0, 512, false], [-8192, 2560, false], [4608, 12288, true], [512, 0, true]] as const) {
		const field = boundaryField(x, z, acrossZ);
		for (const points of [1800, 6000]) {
			let previous: number | undefined;
			for (const [distance, pitch] of [[72, 60], [120, 15], [159, 37], [210, -38], [249, 65], [251, 65]]) {
				// The last two passes join at the same heading and pitch.
				// Compare across the former 250 ly switch as well as along each turn.
				if (distance !== 251) previous = undefined;
				for (const turn of [-2, -1, 0, 1, 2, 1, 0, -1, -2]) {
					const camera = field.camera(distance, turn, pitch);
					const selection = selectTiles(field.manifest, camera, boundaryView, field.lookup, { points });
					if (selection.limited) limited++;
					buildFrame(frame, frameSources(field.manifest, selection.draws),
						{ layer: "realistic", threshold: null, yRange: field.manifest.y });
					if (frame.count > selection.points || selection.points > points) throw new Error("Boundary sweep exceeded budget");
					const pixels = draw(frame, camera);
					let left = 0, right = 0, sum = 0;
					for (let i = 0; i < pixels.length; i += 4) {
						const green = pixels[i + 1];
						sum += 0.2126 * pixels[i] + 0.7152 * green + 0.0722 * pixels[i + 2];
						if (green > 110) {
							if ((i / 4) % width < width / 2) left++;
							else right++;
						}
					}
					if (Math.min(left, right) < Math.max(10, Math.max(left, right) * 0.5))
						throw new Error(`Star seam at ${JSON.stringify(camera)} with ${points} points: ${left} vs ${right} bright pixels`);
					const mean = sum / (width * height);
					if (previous !== undefined) maxJump = Math.max(maxJump, Math.abs(mean - previous));
					previous = mean;
					frames++;
				}
			}
		}
	}
	if (!limited || maxJump > 1) throw new Error(`Boundary sweep failed: ${limited} limited frames, ${maxJump} peak brightness change`);
	return { frames, limited, maxJump };
}
