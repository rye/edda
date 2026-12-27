/** The orrery and the flat map as a part of a page, without the galaxy map around them. */
import { useRouter, useRouterState } from "@tanstack/react-router";
import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { rememberedButtons } from "../explorer/toolbar";
import type { Engine } from "./engine";
import { OrreryLayer, type EngineState } from "./orrery-layer";
import { readPlace, type View } from "./settings";
import type { OrreryRecord } from "./system";

const nothing = () => {};
const hintMs = 1_800;

/** Fills the box that it is in. `controls` is where the time and the list of bodies go. */
export function SystemInPage({ record, title, controls }: { record: OrreryRecord; title: ReactNode; controls: HTMLElement | null }) {
	const router = useRouter();
	const [mapButtons] = useState(rememberedButtons);
	const search = useRouterState({ select: state => state.location.search as Record<string, unknown> });
	const { view = "orrery", body } = readPlace(search);
	const box = useRef<HTMLDivElement>(null);
	const root = useRef<HTMLDivElement>(null);
	const engine = useRef<Engine>(undefined);
	const [state, setState] = useState<EngineState>("loading");
	const [hint, setHint] = useState(false);

	useEffect(() => { engine.current?.setApproach({ share: 1 }); }, [state]);
	// A wheel that passes by scrolls the page. It zooms after a press on the view, and a pinch on a touchpad always does.
	useEffect(() => {
		const element = box.current!;
		let timer: ReturnType<typeof setTimeout> | undefined;
		const wheel = (event: WheelEvent) => {
			if (event.ctrlKey || element.contains(document.activeElement)) return;
			event.stopPropagation();
			setHint(true);
			clearTimeout(timer);
			timer = setTimeout(() => setHint(false), hintMs);
		};
		element.addEventListener("wheel", wheel, { capture: true, passive: true });
		return () => {
			element.removeEventListener("wheel", wheel, { capture: true });
			clearTimeout(timer);
		};
	}, []);

	const change = useCallback((next: { view?: View; body?: number }, replace: boolean) => void router.navigate({
		to: ".", replace, resetScroll: false, search: ((before: object) => ({ ...before, ...next })) as never,
	}), [router]);
	const setView = useCallback((next: View) => change({ view: next === "orrery" ? undefined : next }, false), [change]);
	const setBody = useCallback((next?: number, step = false) => change({ body: next }, step), [change]);

	return <div ref={box} className="orr-page" tabIndex={-1}>
		<OrreryLayer mapButtons={mapButtons} embedded={{ title, controls }} root={root} engine={engine} phase="system" name={record.name} record={record} view={view} body={body} setView={setView} setBody={setBody}
			leave={nothing} zoomOut={nothing} onEngine={setState} />
		<p className="orr-hint" data-on={hint || undefined} aria-hidden="true">Click the view to zoom with the wheel</p>
	</div>;
}
