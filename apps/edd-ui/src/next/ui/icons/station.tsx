/** Eddington's own drawings of the kinds of station, each known by its outline. */
import type { ReactNode } from "react";

const drawings = {
	coriolis: <><path d="M8 3h8l5 5v8l-5 5H8l-5-5V8Z" /><path d="M8 3 5.5 12 8 21M16 3l2.5 9L16 21" opacity=".55" /><path d="M9.5 10.5h5v3h-5Z" fill="currentColor" /></>,
	orbis: <><circle cx="12" cy="12" r="9" /><circle cx="12" cy="12" r="3" fill="currentColor" /><path d="M12 3v6M12 15v6M3 12h6M15 12h6" /></>,
	ocellus: <><circle cx="12" cy="11" r="7.5" /><path d="M4.5 11h15M6 6.8h12M6 15.2h12" opacity=".6" /><path d="M10 18.5h4V22h-4Z" fill="currentColor" /></>,
	dodec: <><path d="M12 2.5 20 6l3 6.5-3.5 7L12 22l-7.5-2.5L1 12.5 4 6Z" /><path d="m12 7 5 3.6-1.9 5.9H8.9L7 10.6Z" fill="currentColor" fillOpacity=".4" /></>,
	asteroid: <><path d="M7 3.5 14.5 3l5 4L21 13l-3 6-7 2.5L4.5 18 3 11Z" /><path d="M9 11h6v3H9Z" fill="currentColor" /><path d="m7 3.5 2 4M21 13l-3-1.5M4.5 18l3-1.5" opacity=".6" /></>,
	outpost: <><path d="M12 2v20M5 7h14M7 16h10" /><path d="M2.5 5H7v4H2.5ZM17 5h4.5v4H17ZM5 14.5h3.5v3H5ZM15.5 14.5H19v3h-3.5Z" fill="currentColor" /></>,
	ship: <><path d="M2 13 6 9h11l5 4-4 4H6Z" /><path d="M8 9V6h6v3M9 13h6" /><path d="M10 13h.01" strokeWidth="2.6" /></>,
	carrier: <><path d="M2 9h20l-3 5H7Z" fill="currentColor" fillOpacity=".3" /><path d="M9 14v4h7v-4M13 9V4h4v5" /><path d="M5 11.5h4" /></>,
	port: <><path d="M2 19h20" /><path d="M5 19a7 7 0 0 1 14 0" fill="currentColor" fillOpacity=".3" /><path d="M12 12V4M9.5 6.5h5" /></>,
	settlement: <><path d="M2 19h20" /><path d="M4 19v-6h5v6M9 19V9l4-2.5V19M15 19v-4h5v4" /><path d="M11 13h.01" strokeWidth="2.4" /></>,
	building: <><path d="M4 21V9M4 9 14 4v17M4 21h16M4 15l10-5M4 9l10 6M4 15l10 6" /><path d="M14 6h7M19 6v4" /></>,
	unknown: <><circle cx="12" cy="12" r="8.5" strokeDasharray="3.5 3.5" /><path d="M12 12h.01" strokeWidth="3" /></>,
} satisfies Record<string, ReactNode>;
export type StationShape = keyof typeof drawings;

const shapes: Record<string, StationShape> = {
	coriolis: "coriolis", orbis: "orbis", ocellus: "ocellus", dodec: "dodec", asteroid_base: "asteroid", outpost: "outpost", mega_ship: "ship", fleet_carrier: "carrier", squadron_carrier: "carrier",
	planetary_port: "port", planetary_outpost: "port", dockable_planet_station: "port", settlement: "settlement", surface_settlement: "settlement", space_construction_depot: "building", planetary_construction_depot: "building", construction_depot: "building",
};
/** The shape of a station of this type, as the API names it. */
export const stationShape = (type?: string | null): StationShape => shapes[type ?? ""] ?? "unknown";

/** Decoration, because the text beside it says the same. */
export const StationIcon = ({ type, size = "1.5em", className }: { type?: string | null; size?: string; className?: string }) =>
	<svg className={className} viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinejoin="round" strokeLinecap="round" aria-hidden="true">
		{drawings[stationShape(type)]}</svg>;
