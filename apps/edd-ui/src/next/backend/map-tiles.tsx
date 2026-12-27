import { useQueryClient } from "@tanstack/react-query";
import { useContext, useEffect, useId, useRef, useState, type ReactNode } from "react";
import { sessionContext } from "../access";
import { bytes, number, statusLabel, useFeed } from "../feeds";
import { Ago, Badge, Button, Empty, Facts, Loading, Meter, Notice, Panel, relativeTime, Segments, Stat, StatStrip, Table, useNow, type Column, type Tone } from "../ui";
import styles from "./map-tiles.module.css";
import { about, checks, differences, findings, lacking, phaseOf, reasonText, share, stepText, unscannedText, waitText, type Check, type Difference, type TileJob, type TileMap, type TilesFeed } from "./tiles";

type Ask =
	| { tiles: "measure" | "build"; unscanned_check: Check } | { tiles: "stop" }
	| { tiles: "discard" | "publish" | "roll_back" | "remove"; generation: string } | { tiles: "schedule"; every_days: number };
type Send = (ask: Ask) => void;

const asked: Record<Ask["tiles"], string> = {
	measure: "for an estimate", build: "for a build", stop: "to stop", discard: "to discard the build", publish: "to publish the new map", roll_back: "to go back to the kept map", remove: "to remove the old map", schedule: "",
};
const answers: Record<string, string> = {
	request_pending: "Something else was asked just before, maybe by another administrator. Nothing was changed. Look below, then try again.",
	request_unavailable: "Nothing was asked. The maintenance service is not running, or the dashboard’s database login lacks the permission.",
	refused: "Nothing was asked, because this account may not do it. Sign in again as an administrator.",
	invalid: "The server did not understand this, and nothing was asked. This page and the server may be of different versions. Reload the page, then try again.",
	unknown: "Nobody knows whether this arrived, because the server did not answer. Look below before you try again.",
};

/** What is live on the galaxy map, and the way to a new one: build, check, publish, and go back. */
export function MapTilesSection() {
	const credentials = useContext(sessionContext);
	const feed = useFeed<TilesFeed>("tiles", credentials);
	return <MapTilesView feed={feed.data} error={feed.status} />;
}

export function MapTilesView({ feed, error }: { feed?: TilesFeed; error?: string }) {
	const credentials = useContext(sessionContext);
	const client = useQueryClient();
	const [busy, setBusy] = useState(false);
	const [answer, setAnswer] = useState<{ tone: Tone; text: string }>();
	/** The feed can repeat an older sample after a request, so nothing else can be pressed until it shows the new one. */
	const [accepted, setAccepted] = useState<{ before: string | null; ask: Ask["tiles"] }>();
	const pending = useRef(false);
	const answered = useRef<HTMLDivElement>(null);
	useEffect(() => {
		if (busy) return;
		pending.current = false;
		// The button that had the focus can be gone now, and the keyboard would start again at the top.
		if ((answer || accepted) && (document.activeElement === document.body || document.activeElement?.matches(":disabled"))) answered.current?.focus({ preventScroll: true });
	}, [answer, accepted, busy]);

	if (credentials.canMaintain === false) return null;
	if (!feed) return error ? <Notice tone="danger">The state of the map cannot be read. This page keeps trying.</Notice> : <Panel><Loading label="Reading the state of the map…" lines={5} /></Panel>;
	const { job, maps = [] } = feed;
	if (feed.status !== "available" || !job) {
		return <Notice tone={feed.status === "migration_required" || feed.status === "permission_required" ? "warn" : "danger"}>
			{feed.status === "migration_required" ? <>The database was not migrated for this page. On the server, run <code>eddington galaxy migrate</code>.</>
				: feed.status === "permission_required" ? <>The dashboard’s database login lacks the permission for this page. On the server, run <code>eddington galaxy migrate --dashboard-login</code> with the name of that login.</>
				: `The state of the map cannot be read: ${statusLabel(feed.status).toLowerCase()}. This page keeps trying.`}
		</Notice>;
	}

	async function send(ask: Ask) {
		if (pending.current) return;
		pending.current = true;
		setBusy(true);
		setAnswer(undefined);
		setAccepted(undefined);
		const outcome = await request(ask, credentials.token);
		if (outcome === "queued") {
			if (ask.tiles === "schedule") setAnswer({ tone: "ok", text: ask.every_days ? "Automatic builds are on." : "Automatic builds are off." });
			else setAccepted({ before: job?.commanded_at ?? null, ask: ask.tiles });
		} else setAnswer({ tone: "warn", text: answers[outcome] ?? answers.unknown });
		if (outcome === "refused") credentials.onRefused?.(answers.refused);
		else await client.invalidateQueries({ queryKey: ["tiles", credentials.revision] });
		setBusy(false);
	}
	const isAsked = accepted !== undefined && accepted.before === job.commanded_at;
	const said = answer ?? (accepted && (isAsked || job.is_waiting) ? { tone: "info" as const, text: `Asked ${asked[accepted.ask]}. The maintenance service takes it within a few seconds.` } : undefined);
	const current = isAsked ? { ...job, is_waiting: true } : job;
	const live = maps.find(({ state }) => state === "live"), kept = maps.find(({ state }) => state === "kept");
	const props = { job: current, live, send: (ask: Ask) => void send(ask), disabled: busy || isAsked || Boolean(error) || !job.worker_ready };
	return <>
		{error && <Notice tone="warn">The last request to the server failed, so this may have changed since. This page keeps trying.</Notice>}
		{!job.worker_ready && <Notice tone="warn">The maintenance service is not running, or it is an older version that builds no maps. Nothing can be built, published or undone until it is back. This page notices by itself.</Notice>}
		<div ref={answered} tabIndex={-1} role="status">{said && <Notice tone={said.tone}>{said.text}</Notice>}</div>
		<LivePanel {...props} kept={kept} others={maps.filter(({ state }) => state === "old" || state === "withdrawn")} />
		<NewPanel {...props} />
		<AutomaticPanel {...props} disabled={busy || Boolean(error)} />
	</>;
}

async function request(ask: Ask, token?: string): Promise<string> {
	try {
		const response = await fetch("/v1/dashboard/maintenance", {
			method: "POST", mode: "same-origin", referrerPolicy: "same-origin", credentials: "same-origin", redirect: "error",
			headers: { "content-type": "application/json", ...token && { authorization: `Bearer ${token}` } },
			body: JSON.stringify({ ...ask, apply: true }),
			signal: AbortSignal.timeout(10000),
		});
		if (response.status === 401 || response.status === 403) return "refused";
		if (response.status === 400) return "invalid";
		const result = await response.json().catch(() => ({})) as { status?: string; error?: string };
		return response.status === 202 && result.status === "queued" ? "queued" : response.status === 409 && result.error ? result.error : "unknown";
	} catch {
		return "unknown";
	}
}

/** A button that asks once more, in its place, before anything happens. Escape takes it back.
 * Its `key` has to be the map that the question is about, so that nobody confirms something for another one. */
function Confirm({ label, name, question, yes, disabled, look, onConfirm }: { label: string; /** For screen readers, if several have the same label. */ name?: string; question: ReactNode; yes: string; disabled: boolean; look?: "primary"; onConfirm: () => void }) {
	const [open, setOpen] = useState(false);
	const id = useId();
	const first = useRef<HTMLButtonElement>(null), group = useRef<HTMLDivElement>(null);
	const was = useRef(false);
	useEffect(() => {
		if (open) group.current?.focus();
		else if (was.current) first.current?.focus();
		was.current = open;
	}, [open]);
	if (!open) return <Button ref={first} look={look} aria-label={name} disabled={disabled} onClick={() => setOpen(true)}>{label}</Button>;
	return <div ref={group} className={styles.ask} role="group" aria-labelledby={id} tabIndex={-1} onKeyDown={event => { if (event.key === "Escape") setOpen(false); }}>
		<p id={id}>{question}</p>
		<div className={styles.go}>
			<Button look="primary" disabled={disabled} onClick={() => { setOpen(false); onConfirm(); }}>{yes}</Button>
			<Button onClick={() => setOpen(false)}>Cancel</Button>
		</div>
	</div>;
}

interface PanelProps { job: TileJob; live?: TileMap; send: Send; disabled: boolean }

function LivePanel({ job, live, kept, others, send, disabled }: PanelProps & { kept?: TileMap; others: TileMap[] }) {
	const now = useNow();
	if (!live) return <Panel title="Live map"><Empty title="No map is published yet">Build one below. Until it is published, the galaxy map has no tiles to show.</Empty></Panel>;
	const { status } = job;
	const missing = lacking(live.format);
	const build = status?.build;
	const isIdle = phaseOf(job) !== "running" && phaseOf(job) !== "waiting";
	return <Panel title="Live map" note="This is what everyone sees on the galaxy map.">
		<div className={styles.tiles}>
			<StatStrip>
				<Stat label="Data from" value={<Ago time={live.started_at} />} note={live.completed_at && <>Published <Ago time={live.completed_at} /></>} />
				<Stat label="Systems" value={number(live.numbers.systems)} />
				<Stat label="Size" value={bytes(live.numbers.payload_bytes)} note={`${number(live.numbers.tiles)} tiles`} />
			</StatStrip>
			<Facts min="9rem" facts={[
				["Format", String(live.format)],
				["3D volume", live.format >= 2 ? "Yes" : "No"],
				["Systems without a scan", live.format >= 3 ? unscannedText(live.numbers) : "Not in this format"],
				...live.unscanned_check ? [["Check for scans", checks[live.unscanned_check]?.label] as [string, ReactNode]] : [],
			]} />
			{missing && <Notice tone="info">{missing}</Notice>}
			{(kept || others.length > 0) && <div className={styles.kept}>
				{kept && <>
					<p><strong>The map before it is kept.</strong> Its data is from <Ago time={kept.started_at} />, with {number(kept.numbers.systems)} systems, {bytes(kept.numbers.payload_bytes)}, in format {kept.format}.</p>
					{status?.back_to === kept.generation
						? <div className={styles.go}><Confirm key={`${live.generation}-${kept.generation}`} label="Go back to it" yes="Go back" disabled={disabled || !isIdle} onConfirm={() => send({ tiles: "roll_back", generation: live.generation })}
							question={<>Show the map from {relativeTime(Date.parse(kept.started_at), now)} again? The live one is withdrawn, and only a new build brings its data back.{lacking(kept.format) && ` ${lacking(kept.format)!.replace("This map", "The kept map").replace(/ A new build.*/, "")}`}</>} /></div>
						: <p className={styles.quiet}>{build ? "Going back is possible when the new map is published or discarded." : "Going back to it is impossible, because the maps do not fit together."}</p>}
				</>}
				{others.length > 0 && <>
					<p>{others.length === 1 ? "One more old map takes" : `${number(others.length)} more old maps take`} {bytes(others.reduce((sum, { numbers }) => sum + numbers.payload_bytes, 0))}.</p>
					<ul className={styles.old}>{others.map(map => <OldMap key={map.generation} map={map} send={send} disabled={disabled || !isIdle}
						found={status?.removable.find(({ generation }) => generation === map.generation)} />)}</ul>
				</>}
			</div>}
		</div>
	</Panel>;
}

function OldMap({ map, found, send, disabled }: { map: TileMap; found?: { last_of_format: boolean }; send: Send; disabled: boolean }) {
	const size = bytes(map.numbers.payload_bytes);
	return <li>
		<span>Map {map.generation}, with data from <Ago time={map.started_at} />, format {map.format}, {size}</span>
		{found ? <Confirm label="Remove" name={`Remove map ${map.generation}`} yes="Remove it" disabled={disabled} onConfirm={() => send({ tiles: "remove", generation: map.generation })}
			question={<>Remove map {map.generation} for good? Later maps can use its {size}, but the free space on the disk does not grow.{found.last_of_format && " A page that was opened before the last update may still show it, and has no map until it is loaded again."}</>} />
			: <span className={styles.quiet}>Can be removed after the next build has begun.</span>}
	</li>;
}

const badges: Record<ReturnType<typeof phaseOf>, [string, Tone] | undefined> = {
	none: undefined, waiting: ["Waiting", "warn"], running: ["Running", "accent"], stopped: ["Stopped", "quiet"], stuck: ["Needs a decision", "warn"], ready: ["Ready to publish", "ok"], leftover: ["Cleanup failed", "warn"],
};

function NewPanel({ job, live, send, disabled }: PanelProps) {
	const { status } = job;
	const phase = phaseOf(job), build = status?.build;
	const problem = job.is_waiting || phase === "leftover" ? undefined : job.refusal ?? job.failure;
	const isDoubtful = phase === "ready" && build?.numbers && findings(build.problems ?? [], build.numbers).some(({ warning }) => warning);
	const badge: [string, Tone] | undefined = isDoubtful ? ["Check the problems", "danger"] : badges[phase];
	return <Panel title="New map" actions={badge && <Badge tone={badge[1]}>{badge[0]}</Badge>}
		note="Nobody sees a new map until it is published. Live capture goes on during a build.">
		<div className={styles.tiles}>
			{problem && !(phase === "stuck" && problem === build?.trouble) && <Notice tone="warn">{reasonText(problem)}</Notice>}
			{status?.other_build && phase !== "waiting" && <Notice tone="info">A build that was started on the command line is running.</Notice>}
			{phase === "none" ? <StartForm job={job} send={send} disabled={disabled} />
				: phase === "ready" && build?.numbers ? <Review job={job} live={live} send={send} disabled={disabled} />
				: phase === "leftover" ? <Leftover job={job} send={send} disabled={disabled} />
				: phase === "waiting" || phase === "running" ? <Progress job={job} send={send} disabled={disabled} />
				: <Unfinished job={job} send={send} disabled={disabled} />}
		</div>
	</Panel>;
}

const activities = { measuring: "Estimating time and space", building: "Building", publishing: "Publishing the new map", discarding: "Discarding the build", removing: "Removing an old map" };

function Progress({ job, send, disabled }: Omit<PanelProps, "live">) {
	const { status, command, is_waiting } = job;
	const build = status?.build, step = build?.step;
	const activity = status?.activity ?? "idle";
	const isBuild = activity === "building" || job.is_wanted && (activity === "measuring" || activity === "idle");
	const asked = { measure: "Estimate", build: "Build", stop: "Stop", discard: "Discard", publish: "Publish", roll_back: "Go back", remove: "Remove an old map" };
	return <>
		{activity === "idle" ? <p>{is_waiting && command && !job.is_wanted && <strong>{asked[command]}: </strong>}{build?.step === "prune" ? "The new map is live. Older ones are removed next." : waitText(job)}</p>
			: <p role="status">{status?.is_stopping ? "It stops at the next safe point, within a minute or so." : job.is_automatic && isBuild ? "This is an automatic build." : `${activities[activity]}.`}</p>}
		{build && step && isBuild && (build.part == null ? <p>{stepText(step)}.</p>
			: <Meter label={stepText(step)} value={build.part * 100} text={`${share(build.part)}${build.seconds_left == null ? "" : `, ${about(build.seconds_left)} left in this step`}`} />)}
		{activity === "publishing" && <p className={styles.quiet}>Every tile is checked once more. This takes some minutes and cannot be stopped.</p>}
		{build?.rows ? isBuild && <p className={styles.quiet}>{number(build.rows)} systems read so far. An import that is due goes first, and the build goes on after it.</p> : null}
		{(isBuild || activity === "measuring" || is_waiting && activity === "idle") && command !== "stop" && <div className={styles.go}>
			<Button disabled={disabled || status?.is_stopping} onClick={() => send({ tiles: "stop" })}>{isBuild ? "Stop the build" : "Cancel"}</Button>
			{isBuild && <span className={styles.quiet}>What is done is kept, and you can continue later.</span>}
		</div>}
	</>;
}

function Leftover({ job, send, disabled }: Omit<PanelProps, "live">) {
	const { generation } = job.status!.build!;
	return <>
		<Notice tone="warn">{reasonText("prune_failed")}</Notice>
		<div className={styles.go}><Button look="primary" disabled={disabled} onClick={() => send({ tiles: "publish", generation })}>Try again</Button></div>
	</>;
}

function Discard({ job, send, disabled }: Omit<PanelProps, "live">) {
	const generation = job.status?.build?.generation;
	return generation === undefined ? null : <Confirm key={generation} label="Discard" yes="Discard it" disabled={disabled} onConfirm={() => send({ tiles: "discard", generation })}
		question="Discard the unfinished map? Everything it has read and drawn is deleted. The live map stays as it is." />;
}

function Unfinished({ job, send, disabled }: Omit<PanelProps, "live">) {
	const build = job.status?.build;
	return <>
		{build?.trouble ? <Notice tone="warn">{reasonText(build.trouble)}</Notice>
			: <p>A build is unfinished{build?.step && `. ${stepText(build.step)}${build.part == null ? "" : `, ${share(build.part)} done`}`}. It goes on from there.</p>}
		<div className={styles.go}>
			{!build?.trouble && <Button look="primary" disabled={disabled} onClick={() => send({ tiles: "build", unscanned_check: build?.unscanned_check ?? "bodies" })}>Continue</Button>}
			<Discard job={job} send={send} disabled={disabled} />
		</div>
	</>;
}

const columns: Column<Difference>[] = [
	{ id: "label", label: "Number", cell: row => row.label, wrap: true },
	{ id: "fresh", label: "New", cell: row => row.fresh, end: true },
	{ id: "live", label: "Live", cell: row => row.live ?? "None", end: true },
	{ id: "change", label: "Change", cell: row => row.change ?? "—", end: true },
];

function Review({ job, live, send, disabled }: PanelProps) {
	const build = job.status!.build!, numbers = build.numbers!;
	const found = findings(build.problems ?? [], numbers, live?.numbers);
	const warnings = found.filter(({ warning }) => warning).length;
	return <>
		<p>The new map is built and waits for you. {warnings ? "Something about it looks wrong, so read this first." : "Compare it with the live one, then publish it."}</p>
		{found.map(({ text, warning }) => <Notice key={text} tone={warning ? "danger" : "info"}>{text}</Notice>)}
		<Table label="The new map beside the live one" columns={columns} rows={differences(numbers, live?.numbers)} rowKey={row => row.id} />
		<Facts min="9rem" facts={[["Format", `${build.format}${live && live.format !== build.format ? `, the live map has ${live.format}` : ""}`], ...build.unscanned_check ? [["Check for scans", checks[build.unscanned_check].label] as [string, ReactNode]] : []]} />
		<div className={styles.go}>
			<Confirm key={build.generation} label="Publish" look="primary" yes={warnings ? "Publish it anyway" : "Publish it"} disabled={disabled} onConfirm={() => send({ tiles: "publish", generation: build.generation })}
				question={warnings ? `The check found ${warnings === 1 ? "a problem" : `${warnings} problems`}. Publish this map for everyone anyway?` : `Publish this map for everyone?${live ? " The live one is kept, so you can go back to it." : ""}`} />
			<Discard job={job} send={send} disabled={disabled} />
		</div>
	</>;
}

function StartForm({ job, send, disabled }: Omit<PanelProps, "live">) {
	const { estimate, status } = job;
	const [check, setCheck] = useState<Check>(estimate?.check ?? "bodies");
	const measured = estimate?.check === check ? estimate : undefined;
	const room = measured && status?.room;
	const isFull = room ? room.needed_bytes > room.free_bytes : false;
	const memory = status?.available_memory_bytes;
	const isOff = disabled || status?.has_volume === false;
	return <>
		{status?.has_volume === false && <Notice tone="info">{reasonText("no_volume")}</Notice>}
		<Segments label="Check for scans" name="unscanned-check" value={check} onChange={value => setCheck(value as Check)} hint={checks[check].text}
			options={[["bodies", checks.bodies.label], ["totals", checks.totals.label]]} />
		{measured ? <>
			<Facts min="9rem" facts={[
				["Time", `${about(measured.read_seconds).replace(/^./, letter => letter.toUpperCase())} to read, then the drawing`],
				["Disk space", room ? `${bytes(room.needed_bytes)} of ${bytes(room.free_bytes)} that may be used` : bytes(measured.scratch_bytes + measured.database_bytes)],
				["Memory", `Up to ${bytes(measured.memory_bytes)}`],
				["Systems", `About ${number(measured.systems)}`],
			]} />
			<p className={styles.quiet}>Estimated from a sample <Ago time={measured.at} />. Imports that are due go first, and add to the time.</p>
		</> : <p className={styles.quiet}>Nothing is estimated for this choice yet. An estimate reads a sample of the systems and changes nothing. A build makes one first, and does not start if the space is not enough.</p>}
		{measured && memory != null && measured.memory_bytes > memory && <Notice tone="warn">This may need more memory than the {bytes(memory)} that the server has free now. The build can then end the maintenance service, which starts over from the last safe point and gives up after three times.</Notice>}
		{isFull && <Notice tone="danger">{reasonText("no_space")}</Notice>}
		<div className={styles.go}>
			<Button look="primary" disabled={isOff || isFull} onClick={() => send({ tiles: "build", unscanned_check: check })}>Build a new map</Button>
			<Button disabled={disabled} onClick={() => send({ tiles: "measure", unscanned_check: check })}>{measured ? "Estimate again" : "Estimate time and space"}</Button>
		</div>
	</>;
}

const intervals = [["0", "Never"], ["7", "1 week"], ["14", "2 weeks"], ["28", "4 weeks"]] as const;

function AutomaticPanel({ job, send, disabled }: PanelProps) {
	const { every_days, status } = job;
	const now = useNow();
	const next = status?.next_automatic_at ? Date.parse(status.next_automatic_at) : undefined;
	return <Panel title="Automatic builds">
		<div className={styles.tiles}>
			<fieldset className={styles.plain} disabled={disabled}>
				<Segments label="Build a new map when the live one is this old" name="every-days" value={String(every_days ?? 0)} options={intervals} onChange={value => send({ tiles: "schedule", every_days: Number(value) })} />
			</fieldset>
			{every_days != null && next !== undefined && job.worker_ready && <p>{status?.build ? "The next one waits until the unfinished map is published or discarded."
				: job.is_wanted ? "A build is on its way."
				: next <= now ? "The next one starts within a few seconds." : <>The next one starts {relativeTime(next, now)}.</>}</p>}
			{every_days == null && job.is_wanted && job.is_automatic && status?.build && <p>The build that is running goes on, and then waits here for you.</p>}
			<p className={styles.quiet}>An automatic build uses the same check for scans as the live map. It publishes itself only if the live map has the same format and the new numbers hold up against it. Otherwise it waits here for you.</p>
		</div>
	</Panel>;
}
