import { Link } from "@tanstack/react-router";
import { TuningPanel, useTuning } from "../explorer/audio/tuning";

export function MapSoundSection() {
	const settings = useTuning();
	return <>
		<p><Link to="/explorer" search={{ tune: "sound" }}>Tune on the galaxy map</Link> to listen while you move.
			Choose a scale, then use Fly to scale to hear its mix at the current target. The anchor is the camera distance in light-years.</p>
		<TuningPanel settings={settings} />
	</>;
}
