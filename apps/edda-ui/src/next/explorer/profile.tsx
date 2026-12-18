import { memo, useCallback, useEffect, useRef, useState } from "react";
import type { Camera } from "./camera";
import type { Landing } from "./landing";
import { cameraOn, landingSweep, maxDuration, maxPoses, readTrack, stats, storageKey, starSweep, sweep, type Pose, type Sample, type Track } from "./track";

type Run = { name: string; samples: Sample[]; environment: string; stops: Landing[] };
type Playback = {
	track: Track; run: Run; expected: Camera; started?: number; previous?: number; ms: number; raf: number; waiting?: number;
};
type Recording = { start: number; poses: Pose[]; timer: number };

function savedTrack() {
	try { return readTrack(window.sessionStorage.getItem(storageKey)); } catch { return; }
}

/** The next pose is scheduled only after the previous pose was actually
 * drawn. Tile-only redraws, discarded React renders and idle RAF ticks
 * can't inflate FPS. The first draw establishes the clock. */
export function useProfile(camera: Camera, apply: (camera: Camera) => void, environment: string, hasTiles: boolean) {
	const [open, setOpen] = useState(false);
	const [track, setTrack] = useState(savedTrack);
	const [active, setActive] = useState<"record" | "play">();
	const [runs, setRuns] = useState<Run[]>([]);
	const [last, setLast] = useState<Landing>();
	const [notice, setNotice] = useState("");
	const [progress, setProgress] = useState("");
	const playback = useRef<Playback>(undefined);
	const recording = useRef<Recording>(undefined);
	const current = useRef(camera);
	current.current = camera;

	const cancel = useCallback(() => {
		if (!playback.current) return;
		window.clearTimeout(playback.current.waiting);
		window.cancelAnimationFrame(playback.current.raf);
		playback.current = undefined;
		setActive(undefined);
		setNotice("Replay cancelled.");
	}, []);
	const save = useCallback(() => {
		const r = recording.current;
		if (!r) return;
		window.clearTimeout(r.timer);
		recording.current = undefined;
		setActive(undefined);
		const ms = Math.min(maxDuration, performance.now() - r.start);
		if (ms > r.poses.at(-1)!.ms && r.poses.length < maxPoses) r.poses.push({ ms, camera: current.current });
		if (r.poses.length < 2) return;
		setTrack(r.poses);
		try {
			window.sessionStorage.setItem(storageKey, JSON.stringify(r.poses));
			setNotice("Track saved in this tab.");
		} catch {
			setNotice("Track available until reload.");
		}
	}, []);
	const record = () => {
		setNotice("");
		setActive("record");
		recording.current = { start: performance.now(), poses: [{ ms: 0, camera: current.current }], timer: window.setTimeout(save, maxDuration) };
	};
	useEffect(() => {
		const r = recording.current;
		if (!r) return;
		const ms = performance.now() - r.start;
		if (ms >= maxDuration) return save();
		const last = r.poses.at(-1)!;
		// Preserve a pause instead of smearing the first subsequent input
		// across the entire stationary interval.
		if (ms - last.ms > 150 && r.poses.length < maxPoses - 1) r.poses.push({ ms: ms - 16, camera: last.camera });
		if (ms > last.ms) r.poses.push({ ms, camera });
		if (r.poses.length >= maxPoses) save();
	}, [camera, save]);
	useEffect(() => {
		const hidden = () => {
			if (document.hidden) {
				cancel();
				save();
			}
		};
		document.addEventListener("visibilitychange", hidden);
		return () => {
			document.removeEventListener("visibilitychange", hidden);
			if (playback.current) {
				window.clearTimeout(playback.current.waiting);
				window.cancelAnimationFrame(playback.current.raf);
			}
			if (recording.current) window.clearTimeout(recording.current.timer);
		};
	}, [cancel, save]);
	const play = (path: Track) => {
		setNotice("");
		setProgress("Starting…");
		setActive("play");
		const expected = cameraOn(path, 0);
		const run: Run = { name: path === landingSweep ? "Landings" : path === sweep ? "Disk sweep" : path === starSweep ? "Star sweep" : "Recording", samples: [], environment, stops: [] };
		playback.current = { track: path, run, expected, ms: 0, raf: 0 };
		apply(expected);
	};
	const finish = useCallback((p: Playback) => {
		playback.current = undefined;
		setActive(undefined);
		setRuns(previous => [p.run, ...previous.slice(0, 1)]);
	}, []);
	const advance = useCallback((p: Playback, now: number) => {
		p.previous = now;
		p.started ??= now - p.ms;
		const stop = p.track === landingSweep ? p.run.stops.length : p.track.length - 1;
		p.raf = window.requestAnimationFrame(() => {
			p.raf = 0;
			p.ms = Math.min(p.track[stop].ms, performance.now() - p.started!);
			p.expected = cameraOn(p.track, p.ms);
			apply(p.expected);
		});
	}, [apply]);
	const landed = useCallback((pose: Camera, result: Landing) => {
		setLast(result);
		const p = playback.current;
		if (!p || p.expected !== pose || p.waiting === undefined) return;
		window.clearTimeout(p.waiting);
		p.waiting = undefined;
		p.run.stops.push(result);
		if (p.run.stops.length === p.track.length) return finish(p);
		// Pause the track clock, excluding tile and blend time from motion FPS.
		p.started = undefined;
		advance(p, performance.now());
	}, [advance, finish]);
	const painted = useCallback((pose: Camera, sample: Omit<Sample, "ms" | "interval" | "pitch" | "distance">) => {
		const p = playback.current;
		if (!p || p.expected !== pose || p.raf) return;
		if (p.run.environment !== environment) return cancel();
		if (p.waiting !== undefined) return;
		const now = performance.now();
		if (p.previous !== undefined) {
			p.run.samples.push({ ...sample, ms: p.ms, interval: now - p.previous, pitch: pose.pitch, distance: pose.distance });
			if (Math.floor(p.ms / 300) !== Math.floor((p.run.samples.at(-2)?.ms ?? 0) / 300)) {
				const recent = stats(p.run.samples.slice(-30));
				setProgress(`${(p.ms / 1000).toFixed(1)} s · ${sample.renderer} · ${recent.fps.toFixed(1)} FPS`);
			}
		}
		if (p.track === landingSweep && p.ms === p.track[p.run.stops.length].ms) {
			const stop = p.run.stops.length + 1;
			setProgress(`Settling view ${stop} of ${p.track.length}…`);
			p.waiting = window.setTimeout(() => {
				cancel();
				setNotice(`View ${stop} still unresolved after 30 s. Check tile availability.`);
			}, 30_000);
			return;
		}
		if (p.ms >= p.track.at(-1)!.ms) return finish(p);
		advance(p, now);
	}, [advance, cancel, environment, finish]);

	const playing = active === "play";
	return { open, setOpen, active, playing, cancel, painted, landed, panel: open && <section className="explorer-profile" aria-label="Camera profiler">
		<h2>Camera profiler</h2>
		{last && <p className="readout">Last settled in {Math.round(last.total)} ms · detail {Math.round(last.detail)} ms · tiles ready {Math.round(last.ready)} ms · {last.batches} {last.batches === 1 ? "update" : "updates"}</p>}
		{active ? <div className="controls">
			<button type="button" onClick={playing ? cancel : save}>{playing ? "Stop replay" : "Save track"}</button>
			<span className="readout">{playing ? progress : "Recording camera · up to 60 s"}</span>
		</div> : <>
			<div className="controls">
				<button type="button" disabled={!hasTiles} onClick={() => play(landingSweep)}>Landings · 4 views</button>
				<button type="button" onClick={() => play(sweep)}>Disk sweep · 14 s</button>
				<button type="button" onClick={() => play(starSweep)}>Star sweep · 72 s</button>
				<button type="button" onClick={record}>{track ? "Re-record" : "Record camera"}</button>
				{track && <button type="button" onClick={() => play(track)}>Replay · {(track.at(-1)!.ms / 1000).toFixed(1)} s</button>}
			</div>
			<p className="caption">{notice || "Run once to load tiles, then compare repeat runs at the same window size. Moving the camera stops replay."}</p>
		</>}
		{runs.map((run, index) => <Result key={index} run={run} />)}
	</section> };
}

const Result = memo(function Result({ run }: { run: Run }) {
	const { renderer, fps, p95, worst, frames } = stats(run.samples);
	// Show the slowest interval in each time bin on a common 0–67 ms
	// scale. The exact worst value remains visible when a bar clips.
	const bins = new Float32Array(120);
	const duration = run.samples.at(-1)!.ms;
	for (const sample of run.samples) {
		const i = Math.min(bins.length - 1, Math.floor(sample.ms / duration * bins.length));
		bins[i] = Math.max(bins[i], sample.interval);
	}
	const path = [...bins].map((ms, i) => `M${i * 2 + 1} 40v-${Math.min(40, ms * 0.6).toFixed(1)}`).join("");
	const slowest = run.samples.find(sample => sample.interval === worst)!;
	const download = (kind: "frames" | "stops") => {
		const csv = (kind === "frames" ? [
			"track_ms,frame_ms,cpu_draw_ms,renderer,items,leaf_systems,tiles,pending,pitch_deg,distance_ly,view",
			...run.samples.map(s => [s.ms, s.interval, s.draw, s.renderer, s.points, s.systems, s.tiles, s.pending, s.pitch, s.distance, run.environment].join(",")),
		] : [
			"stop,track_ms,detail_ms,ready_ms,settled_ms,updates,peak_pending,renderer,view",
			...run.stops.map((s, i) => [i + 1, landingSweep[i].ms, s.detail, s.ready, s.total, s.batches, s.peakPending, renderer, run.environment].join(",")),
		]).join("\n");
		const url = URL.createObjectURL(new Blob([csv], { type: "text/csv" }));
		const link = document.createElement("a");
		link.href = url;
		link.download = `explorer-${kind}-${renderer}-${Date.now()}.csv`;
		link.click();
		window.setTimeout(() => URL.revokeObjectURL(url), 1000);
	};
	return <div className="explorer-result">
		<div className="controls"><strong>{fps.toFixed(1)} FPS</strong> {renderer} · {run.name}<button type="button" onClick={() => download("frames")}>CSV</button>
			{run.stops.length > 0 && <button type="button" onClick={() => download("stops")}>Stops CSV</button>}
		</div>
		<p className="readout">{p95.toFixed(1)} ms p95 · {worst.toFixed(1)} ms worst · {frames} frames</p>
		<svg className="explorer-frame-times" role="img" aria-label="Frame times across the replay. Dashed line at 16.7 milliseconds." viewBox="0 0 240 40" preserveAspectRatio="none">
			<path stroke="currentColor" strokeWidth="1.5" d={path} />
			<path d="M0 30H240" stroke="var(--marker)" strokeDasharray="3 2" />
		</svg>
		<p className="readout">Worst at {(slowest.ms / 1000).toFixed(2)} s · dashed line at 60 FPS</p>
		{run.stops.length > 0 && <details>
			<summary>{(run.stops.reduce((sum, stop) => sum + stop.total, 0) / 1000).toFixed(2)} s settling across {run.stops.length} views</summary>
			{run.stops.map((stop, i) => <p key={i} className="readout">
				{i + 1} · {Math.round(stop.total)} ms total · detail {Math.round(stop.detail)} ms · ready {Math.round(stop.ready)} ms · {stop.batches} {stop.batches === 1 ? "update" : "updates"} · peak {stop.peakPending} pending
			</p>)}
		</details>}
		<p className="readout">{run.environment}</p>
	</div>;
});
