/** Small pictures of bodies for lists, and for the map of a browser that can't draw the others. */
import { Planet, Star } from "../ui/art";
import { compressedRadius } from "./layout";
import type { Entry } from "./system";

/** A body at a place in a drawing. */
export const BodyArt = ({ entry, ...place }: { entry: Entry; x?: number; y?: number; r: number; glow?: number }) =>
	entry.kind === "star" ? <Star type={entry.body.class} {...place} /> : <Planet kind={entry.body.class} ring={entry.rings.length > 0} x={place.x} y={place.y} r={place.r} />;

/** How large the picture of a body is, in units of the font size of the list. */
export const discSize = (entry: Entry) => entry.kind === "star" ? 1.5 + 0.35 * Math.min(2, compressedRadius(entry))
	: entry.moon ? 0.55 + 0.42 * compressedRadius(entry) : 0.7 + 0.72 * compressedRadius(entry);

export function Disc({ entry, size = discSize(entry) }: { entry: Entry; size?: number }) {
	const side = `${size.toFixed(2)}em`;
	return <svg className="orr-disc" data-ringed={entry.rings.length > 0 || undefined} style={{ width: side, height: side }} viewBox="-20 -20 40 40" aria-hidden="true"><BodyArt entry={entry} r={20} glow={1.9} /></svg>;
}
