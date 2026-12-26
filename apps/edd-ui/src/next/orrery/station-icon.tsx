import type { SystemStation } from "./system";

/** Plain marks: a wheel for starports, a mast for outposts, a dome for places on the ground, a hull for ships. */
export function StationIcon({ station }: { station: SystemStation }) {
	const type = station.type ?? "";
	return <svg className="orr-station" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.4" aria-hidden="true">
		{/^(planetary_|settlement|surface_|dockable_planet)/.test(type) ? <path d="M1.5 12.5h13M3.5 12.5a4.5 4.5 0 0 1 9 0M8 8V4" />
			: /carrier|ship/.test(type) ? <path d="M1.5 9.5h13l-2.5 3H4zM5 9.5v-3h4v3M9 6.5h3" />
			: /outpost|depot/.test(type) ? <path d="M8 1.5v13M3.5 5h9M5 10.5h6" />
			: <><circle cx="8" cy="8" r="5.6" /><circle cx="8" cy="8" r="1.6" /><path d="M8 2.4v4M8 9.6v4M2.4 8h4M9.6 8h4" /></>}
	</svg>;
}
