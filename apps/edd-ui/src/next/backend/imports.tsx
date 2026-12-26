import { useQueryClient } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { useContext, useEffect, useRef, useState } from "react";
import { sessionContext } from "../access";
import { lostNames, type Coverage } from "../coverage-days";
import { bytes, type ImportFeed, type SpanshDump } from "../feeds";
import { Ago, Badge, Button, Choice, Icon, Meter, Notice, Panel, type Tone } from "../ui";
import { datesOf, effectsOf, importNames, isActive, isImported, noteOf, reports, tierNames, tiers, workerState, type Report, type Tier, type WorkerState } from "./dumps";
import styles from "./imports.module.css";

type Outcome = "queued" | "pending" | "unavailable" | "refused" | "invalid" | "unknown";
const answers: Record<Exclude<Outcome, "queued">, (names: string) => string> = {
	pending: names => `The ${names} was already in the queue.`,
	unavailable: names => `The ${names} was not accepted. The import worker is stopped or cannot take it yet.`,
	refused: names => `Nothing was requested for the ${names}, because this account may not do it. Sign in again as an administrator.`,
	invalid: names => `The server did not understand the request for the ${names}, and nothing was requested. This page and the server may be of different versions. Reload the page, then try again.`,
	unknown: names => `Nobody knows whether the ${names} was requested, because the server did not answer. Look at the queue below before you try again.`,
};
/** Why nothing can be requested, and until when. */
const waits: Record<Exclude<WorkerState, "ready">, { text: string; until: string }> = {
	busy: { text: "The import worker is busy, and this version of it takes requests only when it is done.", until: "the worker is done" },
	"maybe-busy": { text: "The import worker was busy at its last report, and this version of it takes requests only when it is done. If this stays for hours, check on the server that it still runs.", until: "the worker is done" },
	empty: { text: "Nothing is imported yet that these dumps could extend. The first import runs on the server.", until: "the first import is done" },
	unreported: { text: "There is no report from an import worker. Either none has run yet, or the dashboard's database login cannot read edda_galaxy.maintenance_status. Check both on the server.", until: "a worker reports" },
	stopped: { text: "The import worker is not running. Start it on the server. This page notices by itself.", until: "the import worker is back" },
};
const list = (tiers: readonly Tier[]) => tiers.map(tier => importNames[tier]).join(" and the ");

/** The feed can repeat an older sample after a request, so the accepted ones count as queued until it shows them. */
function useDumps(feed?: ImportFeed) {
	const [accepted, setAccepted] = useState<Partial<Record<Tier, string | null>>>({});
	const dumps = (feed?.spansh_dumps ?? []).map((dump): SpanshDump => accepted[dump.tier] === dump.requested_at
		? { ...dump, state: "queued", can_request: false, requested_at: null, progress: null } : dump);
	return { dumps, accept: (tier: Tier, requested: string | null) => setAccepted(before => ({ ...before, [tier]: requested })) };
}

/** Three large choices, one button, and below it what the worker does with them. */
export function ImportPanel({ feed, coverage, last = Infinity, now, unavailable }: {
	feed?: ImportFeed; now: number;
	/** What is imported. */
	coverage?: Coverage;
	/** The end of the last day that should be covered by now. A dump can bring a newer one. */
	last?: number;
	/** The state may have changed since the last answer, so nothing may be requested. */
	unavailable: boolean;
}) {
	const credentials = useContext(sessionContext);
	const client = useQueryClient();
	const { dumps, accept } = useDumps(feed);
	const [selected, setSelected] = useState<ReadonlySet<Tier>>(new Set());
	const [busy, setBusy] = useState(false);
	const [answer, setAnswer] = useState<{ tone: Tone; text: string }>();
	const pending = useRef(false);
	const worker = feed ? workerState(feed) : "unreported", ready = worker === "ready";
	// A click between the answer and the next render must not send a second request.
	useEffect(() => { if (!busy) pending.current = false; }, [busy]);

	// The button that had the focus can be gone or disabled now, and the keyboard would start again at the top.
	const answered = useRef<HTMLDivElement>(null);
	useEffect(() => {
		if (answer && !busy && (document.activeElement === document.body || document.activeElement?.matches(":disabled"))) answered.current?.focus({ preventScroll: true });
	}, [answer, busy]);

	const activity = reports(dumps, now, ready || worker === "busy" || worker === "maybe-busy", effectsOf(dumps, coverage));
	const [spoken, setSpoken] = useState("");
	const words = JSON.stringify(activity.map(({ tier, word, text, part }) => [tier, word, part === undefined ? text : ""]));
	const heard = useRef<Map<Tier, string>>(undefined);
	useEffect(() => {
		const current = JSON.parse(words) as [Tier, string, string][];
		const changed = heard.current && current.filter(([tier, word]) => heard.current!.get(tier) !== word);
		heard.current = new Map(current.map(([tier, word]) => [tier, word]));
		if (changed?.length) setSpoken(changed.map(([tier, word, text]) => `${importNames[tier]}: ${word}. ${text}`).join(" "));
	}, [words]);

	if (credentials.canMaintain === false) return null;
	const isFree = (dump: SpanshDump) => dump.can_request && !isActive(dump) && !isImported(dump, now);
	const effects = effectsOf(dumps, coverage, new Set(dumps.filter(dump => isFree(dump) && selected.has(dump.tier)).map(({ tier }) => tier)));
	const may = (dump: SpanshDump) => isFree(dump) && !effects[dump.tier]?.refused;
	const chosen = tiers.flatMap(tier => dumps.find(dump => dump.tier === tier && selected.has(tier) && may(dump)) ?? []);
	const sizes = chosen.map(({ latest }) => latest ? Number(latest.bytes) : NaN);
	const size = sizes.reduce((sum, one) => sum + one, 0);

	async function ask(tier: Tier): Promise<Outcome> {
		try {
			const response = await fetch("/v1/dashboard/maintenance", {
				method: "POST", mode: "same-origin", referrerPolicy: "same-origin", credentials: "same-origin", redirect: "error",
				headers: { "content-type": "application/json", ...credentials.token && { authorization: `Bearer ${credentials.token}` } },
				body: JSON.stringify({ spansh: tier, apply: true }),
				signal: AbortSignal.timeout(10000),
			});
			if (response.status === 401 || response.status === 403) return "refused";
			if (response.status === 400) return "invalid";
			const result = await response.json().catch(() => ({}));
			if (response.status === 409) return result.error === "request_pending" ? "pending" : "unavailable";
			return response.status === 202 && result.status === "queued" && result.tier === tier ? "queued" : "unknown";
		} catch {
			return "unknown";
		}
	}
	async function request(wanted: readonly Tier[]) {
		if (unavailable || pending.current || !wanted.length) return;
		pending.current = true;
		setBusy(true);
		setAnswer(undefined);
		const outcomes: [Tier, Outcome][] = [];
		for (const tier of wanted) {
			const accepted = new Set(outcomes.filter(([, outcome]) => outcome === "queued" || outcome === "pending").map(([tier]) => tier));
			// It builds on a longer one that was not accepted.
			if (effectsOf(dumps, coverage, accepted)[tier]?.refused) continue;
			const outcome = await ask(tier);
			outcomes.push([tier, outcome]);
			if (outcome === "queued") accept(tier, feed?.spansh_dumps?.find(dump => dump.tier === tier)?.requested_at ?? null);
			// The others would get the same answer.
			if (outcome === "refused" || outcome === "invalid" || outcome === "unknown") break;
		}
		const of = (wanted: Outcome) => outcomes.filter(([, outcome]) => outcome === wanted).map(([tier]) => tier);
		const problems = (["refused", "invalid", "unknown", "unavailable", "pending"] as const).filter(outcome => of(outcome).length);
		const queued = of("queued"), skipped = wanted.filter(tier => !outcomes.some(([asked]) => asked === tier));
		setAnswer({
			tone: problems.length ? problems[0] === "pending" ? "info" : "warn" : "ok",
			text: [
				...queued.length ? [`The ${list(queued)} ${queued.length === 1 ? "is" : "are"} in the queue.`] : [],
				...problems.map(outcome => answers[outcome](list(of(outcome)))),
				...skipped.length ? [`The ${list(skipped)} ${skipped.length === 1 ? "was" : "were"} not requested.`] : [],
			].join(" "),
		});
		setSelected(before => new Set([...before].filter(tier => !queued.includes(tier) && !of("pending").includes(tier))));
		if (of("refused").length) credentials.onRefused?.(answers.refused(list(of("refused"))));
		else await client.invalidateQueries({ queryKey: ["imports", credentials.revision] });
		setBusy(false);
	}
	const hint = unavailable ? "Imports can be requested when the server answers again."
		: worker !== "ready" ? `Imports can be requested when ${waits[worker].until}.`
		: !dumps.some(may) ? dumps.every(dump => isImported(dump, now)) ? "All three are imported. New dumps come out every day." : dumps.every(({ tier }) => effects[tier]?.refused) ? "None of these can continue the coverage. Status has the steps." : "Nothing more can be requested now."
		: chosen.length ? `${chosen.map(({ tier }) => tierNames[tier]).join(" and ")}${Number.isFinite(size) ? `, ${bytes(size)} to download` : ""}`
		: "Choose one or more.";
	return <Panel title="Import the latest dumps" note="Days that are covered already can be imported again. Older data never replaces newer data.">
		{!feed ? <p className={styles.quiet}>The choices appear when the server answers.</p>
			: !dumps.length ? <Notice tone="warn">This dashboard cannot request imports: its database login lacks the permission, or the database was not migrated.
				On the server, run <code>eddington galaxy migrate --dashboard-login</code> with the name of that login. The scheduled imports go on without it.</Notice>
			: <div className={styles.imports}>
				{worker !== "ready" && !unavailable && <Notice tone={worker === "busy" ? "info" : "warn"}>{waits[worker].text}</Notice>}
				<div className={styles.choices}>{tiers.flatMap(tier => dumps.find(dump => dump.tier === tier) ?? []).map(dump => {
					const { tier, latest } = dump;
					const note = noteOf(dump, now), effect = isImported(dump, now) || isActive(dump) ? undefined : effects[tier];
					const filled = effect?.brings?.filter(({ end }) => end <= last) ?? [];
					const unsupported = ready && !dump.can_request && !isActive(dump) && !isImported(dump, now);
					return <Choice key={tier} label={tierNames[tier]} checked={selected.has(tier) && may(dump)} disabled={unavailable || busy || !may(dump)}
						onChange={on => setSelected(before => new Set(on ? [...before, tier] : [...before].filter(one => one !== tier)))}>
						{latest && <span className={styles.dates}>{datesOf(dump)}<small>{bytes(latest.bytes)}</small></span>}
						<span className={styles.note} data-tone={note.tone}>{note.icon && <Icon name={note.icon} />}{note.text}</span>
						{unsupported ? <span className={styles.note} data-tone="warn"><Icon name="warning" />The worker or the dashboard's database login doesn't support this one yet</span>
							: effect?.refused ? <span className={styles.note} data-tone="warn"><Icon name="warning" />{effect.needs ? `Needs the ${importNames[effect.needs]} first` : "Starts after the end of coverage. Status has the steps"}</span>
							: effect?.brings?.length ? <Badge tone="accent" icon="calendar-check">{filled.length ? `Fills ${lostNames(filled)}` : `Adds ${lostNames(effect.brings)}`}</Badge>
							: effect?.brings && <span className={styles.note}><Icon name="check" />Its days are covered already</span>}
					</Choice>;
				})}</div>
				<div className={styles.go}>
					<Button look="primary" icon="download" disabled={unavailable || busy || !chosen.length} onClick={() => void request(chosen.map(({ tier }) => tier))}>
						{busy ? "Requesting…" : "Import selected"}</Button>
					<span>{hint}</span>
				</div>
				<div ref={answered} role="status" tabIndex={-1}>{answer && <Notice tone={answer.tone}>{answer.text}</Notice>}</div>
				{activity.length > 0 && <section className={styles.activity} aria-labelledby="import-activity">
					<h3 id="import-activity">Latest requests</h3>
					<ol>{activity.map(report => <Activity key={report.tier} report={report} disabled={unavailable || busy || !ready} request={tier => void request([tier])}
						free={tier => { const dump = dumps.find(dump => dump.tier === tier); return Boolean(dump && may(dump)); }} />)}</ol>
				</section>}
			</div>}
		<p className="visually-hidden" role="status">{spoken}</p>
	</Panel>;
}

function Activity({ report: { tier, word, tone, icon, text, at, part, meter, next }, disabled, free, request }: {
	report: Report; disabled: boolean; free: (tier: Tier) => boolean; request: (tier: Tier) => void;
}) {
	return <li data-import={tier}>
		<header><strong>{importNames[tier]}</strong><Badge tone={tone} icon={icon}>{word}</Badge>{at && <Ago className={styles.quiet} time={at} />}</header>
		{part === undefined ? <p>{text}{meter && ` ${meter}.`}</p> : <Meter label={text} value={part * 100} text={meter} tone={tone} />}
		{next && free(next) && <Button icon={next === tier ? "refresh-cw" : "download"} disabled={disabled} onClick={() => request(next)}>
			{next === tier ? "Try again" : `Import ${tierNames[next]} instead`}</Button>}
		{word === "Failed" && !next && <Link to="/backend/status">Open Status</Link>}
	</li>;
}
