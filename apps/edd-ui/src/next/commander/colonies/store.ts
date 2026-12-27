/**
 * The plans as the pages show them. Every change counts at once and is then saved, one version of a plan
 * after the other. What isn't saved yet stays here, whatever happens to the request, until it is saved or
 * the player gives it up. It also outlasts another section of the page, and signing in again.
 */
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useContext, useEffect, useLayoutEffect, useSyncExternalStore } from "react";
import { sessionContext } from "../../access";
import { FeedHttpError, ReaderRefused } from "../../feeds";
import { isBusy, whenBusy } from "../../private-reads";
import { differences } from "../../colony/compare";
import { newId, type Plan } from "../../colony/plan";
import { browserKey, ChangedElsewhere, forgetInBrowser, leftInBrowser, readShelf, removePlan, savePlan, type Kept, type Shelf } from "./keep";

/** Why a change isn't saved: a reason, or something else that was saved meanwhile. That is null if the plan was deleted. */
export type Problem = { why: string } | { other: Kept | null };
export interface Draft {
	/** Null if it is to be deleted. */
	plan: Plan | null;
	system: Plan["system"];
	/** The revision that it is based on. Null for a new plan. */
	was: string | null;
	/** Revisions that were sent. If one of them is there, its answer was lost. */
	sent: readonly string[];
	problem?: Problem;
}
/** What a book needs from the page that shows it. */
interface Page { client: QueryClient; key: readonly unknown[]; onRefused?: () => void }

const typingMs = 600;
const wait = (ms: number) => new Promise(done => setTimeout(done, ms));

function why(error: unknown) {
	if (error instanceof ReaderRefused) return "You are signed out.";
	if (error instanceof FeedHttpError) {
		if (error.code === "too_many_colony_plans") return "You have as many plans as fit. Delete one first.";
		if (error.code === "other_account") return "Somebody else has signed in with this browser.";
		if (error.code === "no_room") return "This browser's storage is full or turned off.";
		if (error.code === "newer_page") return "A newer version of this page changed it. Copy what you need, and reload the page.";
		if (error.status === 400 || error.status === 413) return "The server can't keep something in it.";
		if (isBusy(error)) return "The server is busy.";
	}
	return "The server did not answer.";
}

/** The plans of one account, or of the browser. */
export class Book {
	#drafts: ReadonlyMap<string, Draft> = new Map();
	#sending = new Set<string>();
	#typing = new Map<string, ReturnType<typeof setTimeout>>();
	#listeners = new Set<() => void>();
	#guarded?: Window;
	page!: Page;

	readonly drafts = () => this.#drafts;
	readonly subscribe = (listener: () => void) => { this.#listeners.add(listener); return () => { this.#listeners.delete(listener); }; };
	get #shelf() { return this.page.client.getQueryData<Shelf>(this.page.key); }

	#put(id: string, draft?: Draft) {
		const next = new Map(this.#drafts);
		if (draft) next.set(id, draft);
		else next.delete(id);
		this.#drafts = next;
		this.#guard();
		for (const listener of this.#listeners) listener();
	}
	/** Asks before the window closes, as long as something would be lost. */
	#guard() {
		if (Boolean(this.#guarded) === this.#drafts.size > 0) return;
		const target = this.#guarded ?? window, change = this.#guarded ? "removeEventListener" : "addEventListener";
		target[change]("beforeunload", this.#leave as EventListener);
		target.document[change]("visibilitychange", this.#hide);
		this.#guarded = this.#guarded ? undefined : target;
	}
	#leave = (event: Event) => {
		this.#hide();
		// The browser keeps a plan at once, and then nothing is lost.
		if (this.#shelf?.kept !== "browser" || [...this.#drafts.values()].some(({ problem }) => problem)) event.preventDefault();
	};
	/** A phone may never come back to a page that is hidden. */
	#hide = () => { for (const id of [...this.#typing.keys()]) this.settle(id, true); };

	/** Changes a plan as it is by now, so that two quick changes both count. What is `typing` waits for the last key. */
	change(id: string, next: (plan: Plan) => Plan, typing = false) {
		const draft = this.#drafts.get(id), kept = this.#shelf?.plans.find(({ plan }) => plan.id === id);
		const before = draft ? draft.plan : kept?.plan;
		if (!before) return;
		const plan = { ...next(before), updated_at: new Date().toISOString() };
		this.#put(id, { ...draft ?? { system: plan.system, was: kept!.revision, sent: [] }, plan });
		clearTimeout(this.#typing.get(id));
		if (typing) this.#typing.set(id, setTimeout(() => this.settle(id), typingMs));
		else void this.#send(id);
	}
	/** Goes on with what was not sent, after the plans were loaded again. */
	resume() { for (const [id, { problem }] of this.#drafts) if (!problem && !this.#typing.has(id)) void this.#send(id); }
	/** Saves what was typed without waiting any longer. */
	settle(id: string, leaving = false) {
		if (!this.#typing.has(id)) return;
		clearTimeout(this.#typing.get(id));
		this.#typing.delete(id);
		void this.#send(id, leaving);
	}
	/** Adds a plan, or puts one back that was deleted. */
	add(plan: Plan) {
		this.#put(plan.id, { ...this.#drafts.get(plan.id) ?? { system: plan.system, was: null, sent: [] }, plan });
		void this.#send(plan.id);
	}
	remove(id: string) {
		const draft = this.#drafts.get(id), kept = this.#shelf?.plans.find(({ plan }) => plan.id === id);
		if (!draft && !kept) return;
		this.#put(id, { ...draft ?? { system: kept!.plan.system, was: kept!.revision, sent: [] }, plan: null });
		void this.#send(id);
	}
	again(id: string) {
		const { problem: _, ...draft } = this.#drafts.get(id)!;
		this.#put(id, draft);
		void this.#send(id);
	}
	/** Back to what is saved. */
	giveUp(id: string) {
		this.#put(id);
		// Nobody knows whether a request without an answer arrived.
		void this.page.client.invalidateQueries({ queryKey: this.page.key });
	}
	/** Of two versions. `both` keeps the player's own as another plan and returns its ID. */
	choose(id: string, choice: "mine" | "other" | "both"): string | undefined {
		const { problem, ...draft } = this.#drafts.get(id)!;
		if (!problem || !("other" in problem)) return;
		if (choice === "mine") {
			this.#put(id, { ...draft, was: problem.other?.revision ?? null });
			void this.#send(id);
			return;
		}
		this.#learn(id, problem.other);
		this.#put(id);
		if (choice === "other" || !draft.plan) return;
		const copy = { ...draft.plan, id: newId() };
		this.add(copy);
		return copy.id;
	}

	/** Takes over what is saved now, without reading everything again. */
	#learn(id: string, kept: Kept | null) {
		const { client, key } = this.page;
		// A list that is on its way may be from before this.
		const isReading = client.isFetching({ queryKey: key }) > 0;
		if (isReading) void client.cancelQueries({ queryKey: key });
		client.setQueryData<Shelf>(key, shelf => shelf && { ...shelf, plans: [...kept ? [kept] : [], ...shelf.plans.filter(({ plan }) => plan.id !== id)] });
		if (isReading) void client.invalidateQueries({ queryKey: key });
	}
	async #request(shelf: Shelf, id: string, { plan, was, sent }: Draft, revision: string, leaving: boolean) {
		// A new plan may be there although the answer never came.
		const there = was ?? sent.at(-1);
		for (let failures = 0; ; failures++) {
			try {
				if (plan) await savePlan(shelf, was, { revision, plan }, leaving);
				else if (there) await removePlan(shelf, id, there, leaving);
				return;
			} catch (error) {
				if (!whenBusy.retry(failures, error as Error)) throw error;
				await wait(whenBusy.retryDelay(failures));
			}
		}
	}
	/** Saves the newest version until nothing is left, or until the player has to decide. */
	async #send(id: string, leaving = false) {
		if (this.#sending.has(id)) return;
		this.#sending.add(id);
		try {
			for (let draft; (draft = this.#drafts.get(id)) && !(draft.problem && "other" in draft.problem);) {
				const shelf = this.#shelf, revision = newId(), { plan } = draft;
				if (!shelf) return;
				this.#put(id, { ...draft, sent: [...draft.sent, revision] });
				try {
					await this.#request(shelf, id, draft, revision, leaving);
					this.#learn(id, plan && { revision, plan });
					const saved = this.#drafts.get(id);
					// The player gave it up meanwhile. The page shows that it was saved after all.
					if (!saved) return;
					const { problem: _, ...now } = saved;
					// More was changed meanwhile, on top of this.
					this.#put(id, now.plan === plan ? undefined : { ...now, was: plan && revision });
				} catch (error) {
					const now = this.#drafts.get(id);
					if (!now) return;
					if (!(error instanceof ChangedElsewhere)) {
						this.#put(id, { ...now, problem: { why: why(error) } });
						if (error instanceof ReaderRefused) this.page.onRefused?.();
						// The page follows whoever signed in with another tab.
						else if (error instanceof FeedHttpError && error.code === "other_account") void this.page.client.invalidateQueries({ queryKey: ["account"] });
						return;
					}
					const { now: there } = error;
					if (there && now.sent.includes(there.revision)) this.#put(id, { ...now, was: there.revision });
					else if (there && now.plan && !differences(now.plan, there.plan).length) { this.#learn(id, there); this.#put(id); }
					else this.#put(id, { ...now, problem: { other: there } });
				}
			}
		} finally { this.#sending.delete(id); }
	}

	/** Moves the plans that this browser kept without an account into the account. Returns why it stopped. */
	async takeFromBrowser(): Promise<string | undefined> {
		for (const { revision, plan } of leftInBrowser().plans) {
			let kept: Kept = { revision, plan };
			try {
				try { await savePlan(this.#shelf!, null, kept); } catch (error) {
					if (!(error instanceof ChangedElsewhere)) throw error;
					// It came here before and was changed since, so this version is another plan.
					kept = { revision: newId(), plan: { ...plan, id: newId() } };
					await savePlan(this.#shelf!, null, kept);
				}
				this.#learn(kept.plan.id, kept);
				forgetInBrowser(revision);
			} catch (error) { return why(error); }
		}
	}
}

/** By account, so that nobody ever sees or saves what somebody else left. */
const books = new Map<string, Book>();
export function bookOf(account = "") {
	const book = books.get(account) ?? new Book();
	books.set(account, book);
	return book;
}

export interface Plans {
	/** The last change first. Undefined until they are here. */
	plans?: Plan[];
	shelf?: Shelf;
	drafts: ReadonlyMap<string, Draft>;
	book: Book;
	failed: boolean;
	retry: () => void;
}
export function usePlans(): Plans {
	const client = useQueryClient();
	const { token, account, revision, onRefused } = useContext(sessionContext);
	const book = bookOf(account), key = ["colony-plans", account, revision];
	book.page ??= { client, key };
	useLayoutEffect(() => { book.page = { client, key, onRefused }; });
	const query = useQuery({
		queryKey: key, ...whenBusy, staleTime: 30_000, networkMode: "always",
		queryFn: async ({ signal }) => {
			const shelf = await readShelf(signal, token);
			if (shelf.kept === "browser" || shelf.account === account) return shelf;
			void client.invalidateQueries({ queryKey: ["account"] });
			throw new FeedHttpError(409, "other_account");
		},
	});
	const drafts = useSyncExternalStore(book.subscribe, book.drafts), shelf = query.data;
	const refused = query.error instanceof ReaderRefused;
	useEffect(() => { if (refused) onRefused?.(); }, [refused, onRefused]);
	const isHere = shelf !== undefined;
	useEffect(() => { if (isHere) book.resume(); }, [book, isHere]);
	const inBrowser = shelf?.kept === "browser";
	useEffect(() => {
		if (!inBrowser) return;
		const changed = ({ key: name }: StorageEvent) => { if (name === browserKey || name === null) void client.invalidateQueries({ queryKey: ["colony-plans"] }); };
		window.addEventListener("storage", changed);
		return () => window.removeEventListener("storage", changed);
	}, [inBrowser, client]);
	const plans = shelf && [...[...drafts.values()].flatMap(({ plan }) => plan ?? []), ...shelf.plans.flatMap(({ plan }) => drafts.has(plan.id) ? [] : plan)].sort((a, b) => a.updated_at < b.updated_at ? 1 : -1);
	return { plans, shelf, drafts, book, failed: query.isError && !shelf, retry: () => void query.refetch() };
}
