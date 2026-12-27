/** Small pictures of bodies for lists, and for the map of a browser that can't draw the others. */
import { Star } from "../ui/art";
import { Planet } from "../ui/system-art";
import { compressedRadius, radiusKm } from "./layout";
import type { Entry, SystemModel } from "./system";

/** A body at a place in a drawing. */
export const BodyArt = ({ entry, ...place }: { entry: Entry; x?: number; y?: number; r: number; glow?: number }) =>
	entry.kind === "star" ? <Star type={entry.body.class} {...place} /> : <Planet look={entry.look} rings={entry.ringLooks} radius={radiusKm(entry)} x={place.x} y={place.y} r={place.r} />;

/** How large the picture of a body is, in units of the font size of the list. */
export const discSize = (entry: Entry) => entry.kind === "star" ? 1.5 + 0.35 * Math.min(2, compressedRadius(entry))
	: entry.moon ? 0.55 + 0.42 * compressedRadius(entry) : 0.7 + 0.72 * compressedRadius(entry);

export function Disc({ entry, size = discSize(entry) }: { entry: Entry; size?: number }) {
	const side = `${size.toFixed(2)}em`;
	return <svg className="orr-disc" data-ringed={entry.rings.length > 0 || undefined} style={{ width: side, height: side }} viewBox="-20 -20 40 40" aria-hidden="true"><BodyArt entry={entry} r={20} glow={1.9} /></svg>;
}

/** The two of a pair of stars. Of a pair of pairs, one star stands for each. */
export function PairDisc({ model: { entries }, index, size = 2.3 }: { model: SystemModel; index: number; size?: number }) {
	const star = (at: number): Entry => {
		const { pair, kind, children } = entries[at]!;
		return kind === "star" ? entries[at]! : pair ? star(pair[0]) : star(children.find(child => entries[child]!.kind !== "planet")!);
	};
	const [one, other] = entries[index]!.pair!.map(star) as [Entry, Entry];
	const least = 0.55, part = Math.min(1 / least, Math.max(least, compressedRadius(other) / compressedRadius(one)));
	const r = 13 / Math.max(1, part), side = `${size.toFixed(2)}em`;
	return <svg className="orr-disc" style={{ width: side, height: side }} viewBox="-20 -20 40 40" aria-hidden="true">
		<BodyArt entry={other} x={11} y={8} r={r * part} glow={1.5} /><BodyArt entry={one} x={-8} y={-5} r={r} glow={1.5} />
	</svg>;
}
