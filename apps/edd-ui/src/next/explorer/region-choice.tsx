// Which part of the map a panel is about: what is in view, or a box that somebody drew.
import { useId } from "react";

export interface RegionControl {
	region: "view" | "box";
	setRegion: (region: "view" | "box") => void;
	/** Whether there is a box to go back to. */
	boxed: boolean;
	drawing: boolean;
	startDrawing: () => void;
	/** Makes a box of what is in view. */
	boxView: () => void;
	/** Opens the planner of a trip through the region, in a panel that can. */
	planTrip?: () => void;
}

export function RegionChoice({ region, setRegion, boxed, drawing, startDrawing, boxView, planTrip }: RegionControl) {
	const name = useId();
	return <fieldset className="explorer-region">
		<legend>Region</legend>
		<label><input type="radio" name={name} checked={region === "view"} onChange={() => setRegion("view")} /> Current view</label>
		<label><input type="radio" name={name} checked={region === "box"} disabled={!boxed} onChange={() => setRegion("box")} /> Drawn box</label>
		<div className="controls">
			<button type="button" aria-pressed={drawing} onClick={startDrawing}>Draw box</button>
			<button type="button" onClick={boxView}>Box this view</button>
			{planTrip && <button type="button" data-plan-trip onClick={planTrip}>Plan expedition</button>}
		</div>
	</fieldset>;
}
