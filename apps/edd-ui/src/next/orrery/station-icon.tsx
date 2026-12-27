import { canMove, whereIs } from "../places/whereabouts";
import type { SystemStation } from "./system";

/** Plain marks: a wheel for starports, a mast for outposts, a dome for places on the ground, a hull for ships, and a dot for what nobody knows. The ring is dashed if its place is worked out. */
export function StationIcon({ station, more = 0, ...place }: { station: SystemStation; /** How many stations share the mark, instead of its kind. */ more?: number; x?: number; y?: number; width?: number; height?: number }) {
	const where = whereIs(station);
	return <svg className="orr-station" viewBox="0 0 20 20" fill="none" stroke="currentColor" strokeWidth="1.2" strokeLinejoin="round" aria-hidden="true" {...place}>
		<circle cx="10" cy="10" r="9" className="orr-station-ground" strokeDasharray={station.guess && !more ? "3.2 2.4" : undefined} />
		{more ? <text x="10" y="13.4" textAnchor="middle" fill="currentColor" stroke="none" fontSize="9" fontWeight="600">{more > 99 ? "99+" : `+${more}`}</text>
			: where === "ground" ? <path d="M5 13h10M6.5 13a3.5 3.5 0 0 1 7 0M10 9.5V6" />
			: canMove(station) ? <path d="M4.5 10.5h11l-2 3h-7zM7.5 10.5V8h3.5v2.5" />
			: !where ? <path d="M10 10h.01" strokeWidth="4" strokeLinecap="round" />
			: /outpost|depot/.test(station.type ?? "") ? <path d="M10 5v10M6.5 7.5h7M7.8 12h4.4" />
			: <path d="M10 5.2l4.2 2.4v4.8L10 14.8l-4.2-2.4V7.6zM10 8.6v2.8M8.6 10h2.8" />}
	</svg>;
}
