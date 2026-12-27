// Bookmarks on the galaxy map: a small ribbon at each system, below the other marks, and its title where there is room.
import { project, type Projection, type Vec3, type Viewport } from "../explorer/camera";
import type { Mark } from "../explorer/overlay";
import type { Bookmark, Color } from "./api";

export interface BookmarkMark { address: string; position: Vec3; color: Color; label: string }

/** The same as in the style sheet. A canvas can't read them from there for each mark. */
const fills: Record<Color, string> = { blue: "#56aefb", green: "#5fd08f", yellow: "#ffe45c", orange: "#ff9a2e", red: "#ff7a6b", purple: "#c58bff" };
/** More titles than this say nothing anymore, and each costs time in every frame. */
const mostNames = 40;

/** One mark for each system, as the newest bookmark there has it. */
export function bookmarkMarks(bookmarks: readonly Bookmark[]): BookmarkMark[] {
	const systems = new Map<string, { first: Bookmark; more: number }>();
	for (const bookmark of bookmarks) {
		if (!bookmark.system_address || !bookmark.position) continue;
		const known = systems.get(bookmark.system_address);
		if (known) known.more++;
		else systems.set(bookmark.system_address, { first: bookmark, more: 0 });
	}
	return [...systems].map(([address, { first: { position, color, title }, more }]) => ({
		address, color, position: { x: position![0], y: position![1], z: position![2] },
		label: `${title.length > 32 ? `${title.slice(0, 31).trimEnd()}…` : title}${more ? ` +${more}` : ""}`,
	}));
}

type Drawn = Mark & { label: string };

/** Room for the ribbon and its dark edge, in CSS pixels. */
const size = 14;
const ribbons = new Map<string, HTMLCanvasElement>();
/** One picture for each color, because hundreds of shapes would cost six times as much in every frame. */
function ribbon(color: Color, halo: string, dpr: number) {
	const key = `${color} ${halo} ${dpr}`, known = ribbons.get(key);
	if (known) return known;
	const picture = document.createElement("canvas");
	picture.width = picture.height = Math.ceil(size * dpr);
	const ctx = picture.getContext("2d");
	if (ctx) {
		ctx.setTransform(dpr, 0, 0, dpr, dpr * size / 2, dpr * size / 2);
		ctx.beginPath();
		for (const [x, y] of [[-3.5, -5], [3.5, -5], [3.5, 5], [0, 2], [-3.5, 5]] as const) ctx.lineTo(x, y);
		ctx.closePath();
		ctx.lineWidth = 2.5;
		ctx.lineJoin = "round";
		ctx.strokeStyle = halo;
		ctx.stroke();
		ctx.fillStyle = fills[color];
		ctx.fill();
	}
	ribbons.set(key, picture);
	return picture;
}

/** Draws the ribbons that are in view, and says where. */
export function drawBookmarks(ctx: CanvasRenderingContext2D, p: Projection, viewport: Viewport, marks: readonly BookmarkMark[], halo: string, dpr: number): Drawn[] {
	const drawn: Drawn[] = [];
	for (const { address, position, color, label } of marks) {
		const at = project(p, position);
		if (!at || at.x < -8 || at.y < -8 || at.x > viewport.width + 8 || at.y > viewport.height + 8) continue;
		ctx.drawImage(ribbon(color, halo, dpr), at.x - size / 2, at.y - size / 2, size, size);
		drawn.push({ address, position, x: at.x, y: at.y, label });
	}
	return drawn;
}

const widths = new Map<string, number>();
/** Adds the titles beside what is drawn already. One that would cover another name or mark is left out. */
export function nameBookmarks(ctx: CanvasRenderingContext2D, viewport: Viewport, drawn: readonly Drawn[], others: readonly Mark[], colors: { text: string; halo: string }): Mark[] {
	const taken = others.flatMap(({ name }) => name ? [name] : []);
	const named = new Set(others.filter(({ name }) => name).map(({ address }) => address));
	let names = 0;
	ctx.font = "12px system-ui, sans-serif";
	ctx.lineWidth = 3;
	ctx.strokeStyle = colors.halo;
	ctx.fillStyle = colors.text;
	return drawn.map(({ label, ...mark }) => {
		if (names >= mostNames || named.has(mark.address)) return mark;
		let width = widths.get(label);
		if (width === undefined) {
			if (widths.size > 2000) widths.clear();
			widths.set(label, width = ctx.measureText(label).width);
		}
		const left = mark.x + 8, right = left + width, baseline = mark.y + 4;
		if (right > viewport.width - 4 || baseline < 14 || baseline > viewport.height - 5) return mark;
		if (taken.some(box => Math.abs(box.baseline - baseline) < 16 && left < box.right + 6 && right + 6 > box.left)) return mark;
		if (drawn.some(other => other.address !== mark.address && Math.abs(other.y - mark.y) < 11 && other.x > mark.x && other.x < right + 5)) return mark;
		const name = { left, right, baseline };
		taken.push(name);
		names++;
		ctx.strokeText(label, left, baseline);
		ctx.fillText(label, left, baseline);
		return { ...mark, name };
	});
}
