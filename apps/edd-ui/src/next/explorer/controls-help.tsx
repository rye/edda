// The explorer's "Map help" panel: every way to move the map, and the legend,
// which small screens have no room to show beside the map.
import { useEffect, useId, useRef, type ReactNode } from "react";

const pointer: readonly (readonly [string, string])[] = [
	["Drag", "Pan in 2D, orbit in 3D"],
	["Shift-drag or right-drag", "Pan in 3D"],
	["Height grip", "Drag vertically in 3D. Double-click to return to the galactic plane."],
	["Scroll", "Zoom"],
	["Click", "Select a system, also by its name, or open a cell"],
	["Double-click", "Go into a system"],
	["Scroll in at the closest view", "Go into the selected system, or the one at the pointer"],
];
const touch: readonly (readonly [string, string])[] = [
	["Finger or pen", "Drag to pan, flick to glide, touch to stop"],
	["Two fingers side by side", "Slide up toward the horizon or down toward overhead in 3D. Lift before switching between tilt and other gestures. In 2D, pan."],
	["Height grip", "Drag up or down in 3D to move the map vertically. Flick to glide, touch to stop. Double-tap to return to the galactic plane."],
	["Map buttons", "Turn on in Options. Tap or hold a button to zoom, turn or tilt."],
	["Pinch", "Zoom around the midpoint and, at the closest view, go into a system"],
	["Twist", "Turn around the midpoint in 3D"],
	["Tap", "Select a system, also by its name, or open a cell"],
	["Double-tap", "Go into a system"],
];
const keys: readonly (readonly [string, string])[] = [
	["Page Up and Page Down", "Raise or lower the view in 3D. With the height grip focused, arrows change height, Home and End go to 5,000 ly below and above the plane, and Enter returns to the plane."],
	["Arrows", "Pan"],
	["+ and −", "Zoom"],
	["Q and E", "Turn in 3D"],
	["R and V", "Tilt in 3D"],
	["2 and 3", "Switch projection"],
	["0", "Reset the view"],
	["Enter", "Select at the ring in the center"],
	["Escape", "Close the selection or panel"],
	["/", "Search for a system"],
	["C", "Fly to your last confirmed position"],
	["T", "Nearest targets"],
	["O", "Go into the selected system"],
	["[ and ]", "Change the age threshold"],
	["H", "Hide or show the legend, scale and position"],
	["Shift+H", "Hide or show the toolbar and the page's header. This works anywhere on the page except in text fields, lists of choices and the search over the map."],
	["F", "Full screen"],
	["?", "Show or hide this help"],
];

function Controls({ title, rows }: { title: string; rows: readonly (readonly [string, string])[] }) {
	return <>
		<h3>{title}</h3>
		<dl>{rows.map(([input, effect]) => <div key={input}><dt>{input}</dt><dd>{effect}</dd></div>)}</dl>
	</>;
}

export function ControlsHelp({ part, close, children }: { /** What to show first. */ part: "controls" | "legend"; close: () => void; children: ReactNode }) {
	const heading = useId();
	const legendHeading = useRef<HTMLHeadingElement>(null);
	useEffect(() => {
		if (part === "legend") legendHeading.current?.focus();
	}, [part]);
	const legend = <>
		<h3 ref={legendHeading} tabIndex={-1}>Legend</h3>
		<div className="explorer-help-legend">{children}</div>
	</>;
	return <section className="panel explorer-help" aria-labelledby={heading} onKeyDown={event => {
		if (event.key !== "Escape") return;
		event.preventDefault();
		event.stopPropagation();
		close();
	}}>
		<div className="system-panel-header"><h2 id={heading}>Map help</h2>
			<button type="button" onClick={close} aria-label="Close map help">×</button></div>
		{part === "legend" && legend}
		<Controls title="Touch" rows={touch} />
		<Controls title="Mouse" rows={pointer} />
		<Controls title="Keyboard, with the map focused" rows={keys} />
		{part === "controls" && legend}
	</section>;
}
