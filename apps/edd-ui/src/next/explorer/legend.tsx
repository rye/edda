// What hue, brightness and points mean: in short beside the map, and in full in the map's help.
import { useId } from "react";
import { number } from "../feeds";
import { Icon } from "../ui";
import type { Camera } from "./camera";
import type { SizeClass } from "./potential";
import { PotentialKey, PotentialLegend, potentialRamp } from "./potential-panel";
import type { AgeStep } from "./region";
import {
	ageStops, brightDensity, densityStops, diskStops, hazeLift, hazeLimit, hazeOpacity, populatedColor, starColor, toneRange, unknownColor, type FrameMode,
} from "./splat";
import { spectrum } from "./stellar";
import type { Toggle } from "./toolbar";

/** What the colors can mean. Exploration potential lies over the realistic map, so the map itself does not know it. */
export type MapReading = FrameMode | "potential";

export interface Reading {
	mode: MapReading;
	/** The size class of the cubes that have estimates now. */
	size?: SizeClass;
	step?: AgeStep;
	steps: readonly AgeStep[];
	camera: Camera;
	/** Whether systems are drawn as points now. */
	points: boolean;
	/** How many of them have the color of their class. */
	classified: number;
	/** Whether samples of the cloud are drawn as fine specks. */
	specks: boolean;
}

/** A density in systems per square light year, as a count per whole area. */
const perArea = (density: number) => density >= 1 ? `${number(Math.round(density))} per ly²` : `1 per ${number(Math.round(1 / density))} ly²`;

/** The title of a reading, its colors and what the two ends of them stand for. */
function ramp({ mode, step, steps, camera }: Reading): { title: string; stops: readonly string[]; opacity?: number; ends: readonly string[] } {
	if (mode === "potential") return potentialRamp;
	if (mode === "realistic") {
		const haze = hazeLimit(hazeLift(camera.distance), camera.mode === "3d" ? camera.pitch : 90);
		return { title: "Known systems", stops: diskStops, opacity: 0.5 + hazeOpacity / 2, ends: [perArea(haze / toneRange), `${perArea(haze)} or more`] };
	}
	if (mode === "density") return { title: "Known systems", stops: densityStops, ends: [perArea(brightDensity / toneRange), `${perArea(brightDensity)} or more`] };
	if (mode === "stale" && step) return { title: `Share not seen in ${step.label}`, stops: ageStops, ends: ["None stale", "All stale"] };
	const oldest = steps.at(-1);
	return { title: "Last seen", stops: ageStops, ends: ["Recently", oldest ? `${oldest.label} ago or more` : "Long ago"] };
}

const Ramp = ({ stops, opacity }: { stops: readonly string[]; opacity?: number }) =>
	<div className="density-ramp" style={{ background: `linear-gradient(to right, ${stops.join(", ")})`, opacity }} aria-hidden="true" />;
const Ends = ({ ends }: { ends: readonly string[] }) => <p className="readout explorer-legend-ends">{ends.map(end => <span key={end}>{end}</span>)}</p>;
const Swatch = ({ color, point }: { color: string; point?: boolean }) =>
	<span className={`explorer-swatch${point ? " explorer-swatch-point" : ""}`} style={{ background: color }} aria-hidden="true" />;
const Classes = () => <div className="explorer-spectrum">{Object.entries(spectrum).map(([label, [color]]) => <span key={label} style={{ color }}>{label}</span>)}</div>;

/** The box beside the map. All of it is one button that folds it to its title and colors, except for the one that explains more. */
export function LegendBox({ folded, help, ...reading }: Reading & { folded: Toggle; help: Toggle }) {
	const { title, stops, opacity, ends } = ramp(reading);
	const aged = reading.mode === "age" || reading.mode === "stale";
	const keys = useId(), marked = aged || reading.points;
	return <div className="explorer-legend" role="group" aria-label="Legend" data-folded={folded.on || undefined}>
		<button type="button" className="explorer-legend-title" aria-expanded={!folded.on} aria-controls={keys} title={folded.on ? "Open the legend" : "Fold the legend"}
			onClick={folded.toggle}><span>{title}</span><Icon name={folded.on ? "chevron-up" : "chevron-down"} /></button>
		<Ramp stops={stops} opacity={opacity} />
		<div id={keys} hidden={folded.on}>
			{reading.mode === "potential" ? <PotentialKey size={reading.size} /> : <Ends ends={ends} />}
			{reading.classified > 0 && <Classes />}
			<div className="explorer-legend-foot">
				{marked && <p className="readout explorer-legend-keys">
					{aged && <span><Swatch color={unknownColor} />Never dated</span>}
					{reading.points && <span><Swatch point color={aged ? ageStops[0] : starColor} />One system</span>}
					{reading.points && !aged && <span><Swatch point color={populatedColor} />Populated</span>}
				</p>}
				{/* Without marks to name, it has room for its words. */}
				<button type="button" className="explorer-legend-help" aria-label="Explain the legend" title="Explain the legend" aria-expanded={help.on} onClick={help.toggle}>
					{!marked && <span>Explain the legend</span>}<Icon name="info" /></button>
			</div>
		</div>
	</div>;
}

/** Everything about the current reading, in sentences. */
export function Legend(reading: Reading) {
	const { mode, classified, camera, specks } = reading;
	const { title, stops, opacity, ends } = ramp(reading);
	const aged = mode === "age" || mode === "stale";
	if (mode === "potential") return <>
		<p className="readout explorer-legend-title">{title}</p>
		<PotentialLegend size={reading.size} />
	</>;
	return <>
		<p className="readout explorer-legend-title">{title}</p>
		<Ramp stops={stops} opacity={opacity} />
		<Ends ends={ends} />
		{aged && <p className="readout explorer-legend-key"><Swatch color={unknownColor} />Never dated</p>}
		<p className="readout">{mode === "realistic" ? `The haze is systems too many to tell apart, per square light year of the view.${specks ? " Fine specks sample the cloud." : ""}`
			: mode === "density" ? "Brightness is systems per square light year of the view, on the same scale at every zoom."
				: "Brighter means more systems per square light year, on the same scale at every zoom."}</p>
		<p className="readout explorer-legend-key"><Swatch point color={aged ? ageStops[0] : starColor} />A point is one system where stars resolve. Zoom in to separate them.</p>
		{!aged && <p className="readout explorer-legend-key"><Swatch point color={populatedColor} />{classified ? "Populated, no class tint." : "A populated system."}</p>}
		{classified > 0 && <>
			<Classes />
			<p className="readout">Nearby stars use reported class for tint and relative brightness. Coverage is partial. Brightness is illustrative.</p>
		</>}
		<p className="readout">{camera.mode === "3d" && mode === "realistic"
			? "Within 80 ly, the density haze gives way to nearby stars and a soft background glow. The glow is illustrative."
			: "Within 80 ly of the target, 3D shows nearby stars alone."}</p>
	</>;
}
