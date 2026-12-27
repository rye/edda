// All bookmarks of a player, to find again, sort and change.
import { Link, useRouter } from "@tanstack/react-router";
import { useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { gapText, seenText } from "../explorer/commander";
import { usePageLocation } from "../page-location";
import { distance, useCommanderPlace } from "../places/api";
import { count } from "../places/names";
import { explorerSearch } from "../search-columns";
import {
	Ago, Button, ButtonLink, Chip, Chips, Choices, classes, CopyButton, Empty, ErrorNotice, Field, Hero, Icon, Loading, Panel, SystemName, Table, useChoice, useNow, type Column, type IconName,
} from "../ui";
import { colors, isBlank, kindOf, limits, pageOf, plain, readTags, type Bookmark, type Change, type Own } from "./api";
import styles from "./bookmarks.module.css";
import { BookmarkButton } from "./button";
import { useBookmarkReading, type Bookmarks } from "./state";

const kinds: Record<ReturnType<typeof kindOf>, { icon: IconName; label: string }> = {
	system: { icon: "sun", label: "System" }, body: { icon: "globe", label: "Star, planet or moon" }, station: { icon: "warehouse", label: "Station" },
};
/** Each tag once, however it is written, with how many have it. The most used first. */
function allTags(bookmarks: readonly Bookmark[]) {
	const tags = new Map<string, { id: string; label: string; count: number }>();
	for (const tag of bookmarks.flatMap(({ tags }) => tags)) {
		const id = tag.toLowerCase(), known = tags.get(id);
		if (known) known.count++;
		else tags.set(id, { id, label: tag, count: 1 });
	}
	return [...tags.values()].sort((a, b) => b.count - a.count || a.label.localeCompare(b.label, "en"));
}
const has = (bookmark: Bookmark, tag: string) => bookmark.tags.some(own => own.toLowerCase() === tag.toLowerCase());
const matches = ({ title, name, system_name, note, tags }: Bookmark, text: string) =>
	[title, name, system_name ?? "", note, ...tags].some(part => part.toLowerCase().includes(text));

export function BookmarksView() {
	const { bookmarks, failed, absent, retry } = useBookmarkReading();
	return <>
		<Hero size="small" title="Bookmarks" lede={bookmarks?.kept === "browser" ? "Your own places in the galaxy. They are kept in this browser only." : "Your own places in the galaxy. Only you can see them."} />
		{bookmarks ? <Library bookmarks={bookmarks} /> : absent ? <Empty title="No bookmarks here" icon="bookmark">This server is too old to keep any.</Empty>
			: failed ? <ErrorNotice retry={retry}>Your bookmarks could not be loaded.</ErrorNotice> : <Loading label="Loading your bookmarks" lines={6} />}
	</>;
}

function Library({ bookmarks }: { bookmarks: Bookmarks }) {
	const router = useRouter();
	const list = bookmarks.bookmarks;
	const editing = (usePageLocation().search as { edit?: string }).edit;
	const edit = (place?: string) => void router.navigate({ to: ".", replace: true, resetScroll: false, search: ((search: object) => ({ ...search, edit: place })) as never });
	// If another device removes the one in the form, what was typed must not go with it.
	const open = editing === undefined ? undefined : bookmarks.byPlace.get(editing);
	const [last, setLast] = useState(open);
	if (open !== last && (open || editing === undefined)) setLast(open);
	const gone = !open && last?.place === editing ? last : undefined;
	const all = useMemo(() => gone ? [gone, ...list] : list, [gone, list]);
	const here = useCommanderPlace(), now = useNow();
	const tags = useMemo(() => allTags(all), [all]);
	const choices = useMemo(() => [{ id: "", label: "All", count: all.length }, ...tags], [all, tags]);
	const tag = useChoice(choices, "tag");
	const [text, setText] = useState("");
	const [selected, select] = useState<ReadonlySet<string>>(new Set());
	// A new bookmark comes first, whatever order the list had before.
	const [arrived] = useState(editing !== undefined);
	const query = text.trim().toLowerCase();
	const rows = useMemo(() => all.filter(bookmark => bookmark.place === editing || (!tag || has(bookmark, tag)) && matches(bookmark, query)), [all, tag, query, editing]);
	const chosen = rows.filter(({ place }) => selected.has(place));
	const position = here?.position;
	const columns = useMemo((): Column<Bookmark>[] => [
		{ id: "added", label: "Date added", descending: true, value: row => row.added_at_unix },
		{ id: "title", label: "Name", value: row => row.title },
		...position ? [{ id: "distance", label: "Distance from you", value: (row: Bookmark) => row.position ? distance(position, row.position) : null }] : [],
	], [position]);
	const { box, onFocus } = useFocusInList(rows);
	if (!all.length) return <div ref={box}><Empty title="No bookmarks yet" icon="bookmark" action={<div className={styles.actions}>
		<ButtonLink look="primary" icon="orbit" to="/explorer">Open the galaxy map</ButtonLink><ButtonLink icon="search" to="/search">Search</ButtonLink></div>}>
		Press <Icon name="bookmark" label="the bookmark button" className={styles.inline} /> beside the name of a system, station, star or planet to keep it here. You can then add a note, a color and tags.</Empty></div>;
	const mark = (place: string) => select(new Set(selected.has(place) ? [...selected].filter(one => one !== place) : [...selected, place]));
	return <div ref={box} onFocus={onFocus}><Panel title={query || tag ? `${rows.length} of ${count(all.length, "bookmark")}` : count(all.length, "bookmark")}
		note={here && <>Distances are from your last confirmed position, {here.name ?? "an unnamed system"}, {seenText(here, now)}.{here.gap && gapText}</>}>
		<div className={styles.filters}>
			<input type="search" aria-label="Find a bookmark" placeholder="Name, note or tag" value={text} onChange={event => setText(event.target.value)} />
			{tags.length > 0 && <Choices choices={choices} label="Tags" name="tag" />}
		</div>
		{chosen.length > 0 && <Selected bookmarks={bookmarks} chosen={chosen} total={rows.length} all={() => select(new Set(rows.map(({ place }) => place)))} none={() => select(new Set())}
			remove={() => { bookmarks.remove(chosen); select(new Set()); if (chosen.some(({ place }) => place === editing)) edit(); }} />}
		<Table label="Bookmarks" columns={columns} rows={rows} rowKey={row => row.place} sort={["added", true]} remember={arrived ? undefined : "bookmarks"}
			empty={<Empty title="Nothing matches" icon="search">Try another word, or choose All.</Empty>}
			card={row => row.place === editing ? <Edit key={row.place} bookmark={row} isGone={row === gone} tags={tags.map(({ label }) => label)} bookmarks={bookmarks} close={() => edit()} />
				: <Card bookmark={row} away={position && row.position ? distance(position, row.position) : undefined} selected={selected.has(row.place)} select={() => mark(row.place)} edit={() => edit(row.place)} />} />
	</Panel></div>;
}

/** Keeps the keyboard in the list when what had the focus goes, such as a card that is removed. */
function useFocusInList(rows: unknown) {
	const box = useRef<HTMLDivElement>(null), last = useRef<{ element: HTMLElement; index: number }>(undefined);
	useEffect(() => {
		if (!last.current || last.current.element.isConnected) return;
		const { index } = last.current;
		last.current = undefined;
		if (document.activeElement && document.activeElement !== document.body) return;
		const cards = box.current!.querySelectorAll<HTMLElement>("article [aria-pressed]");
		// The next card has its place now. After the last one that is the one before it.
		const next = index < 0 ? undefined : cards[Math.min(index, cards.length - 1)];
		(next ?? box.current!.querySelector<HTMLElement>("input[type=search], a"))?.focus();
	}, [rows]);
	return {
		box, onFocus: ({ target }: { target: EventTarget }) => {
			const element = target as HTMLElement, cards = [...box.current!.querySelectorAll("article")];
			last.current = { element, index: cards.findIndex(card => card.contains(element)) };
		},
	};
}

/** What can be done to several at once. */
function Selected({ bookmarks, chosen, total, all, none, remove }: { bookmarks: Bookmarks; chosen: readonly Bookmark[]; total: number; all: () => void; none: () => void; remove: () => void }) {
	const [text, setText] = useState(""), [saving, setSaving] = useState(false);
	const tags = readTags(text);
	const problem = tagProblem(tags) ?? (chosen.some(({ tags: own }) => readTags([...own, ...tags].join(",")).length > limits.tags) ? `A bookmark can have ${limits.tags} tags.` : undefined);
	return <form className={styles.selected} aria-label="Selected bookmarks" onSubmit={async event => {
		event.preventDefault();
		if (!tags.length || problem || saving) return;
		setSaving(true);
		const saved = await bookmarks.change({ places: chosen.map(({ place }) => place), add_tags: tags });
		setSaving(false);
		// What could not be saved stays, unless somebody wrote on.
		if (saved) setText(now => now === text ? "" : now);
	}}>
		<strong role="status">{chosen.length} selected</strong>
		{chosen.length < total && <Button look="quiet" onClick={all}>Select all {total}</Button>}
		<Button look="quiet" onClick={none}>Clear</Button>
		<label>Tag <input type="text" value={text} onChange={event => setText(event.target.value)} aria-invalid={problem ? true : undefined} /></label>
		<Button type="submit" icon="plus">Add tag</Button>
		<Button icon="x" onClick={remove}>Remove</Button>
		{problem && <small role="alert">{problem}</small>}
	</form>;
}

function Card({ bookmark, away, selected, select, edit }: { bookmark: Bookmark; away?: number; selected: boolean; select: () => void; edit: () => void }) {
	const { title, name, note, tags, color, system_name, system_address, position } = bookmark;
	const kind = kindOf(bookmark), page = pageOf(bookmark);
	return <article className={classes(styles.card, styles[color])} aria-label={title}>
		<header>
			<input type="checkbox" aria-label={`Select ${title}`} checked={selected} onChange={select} />
			<h3><Link {...page as { to: string }}>{title}</Link></h3>
			<Button look="quiet" icon="pencil" aria-label={`Edit ${title}`} title="Edit" data-edit={bookmark.place} onClick={edit} />
			<BookmarkButton place={bookmark} />
		</header>
		<div className={styles.place}><Icon name={kinds[kind].icon} label={kinds[kind].label} /><span>{name}<CopyButton text={name} /></span>
			{kind !== "system" && system_name && <span>in <SystemName name={system_name} address={system_address} /></span>}</div>
		{note && <p>{note}</p>}
		{tags.length > 0 && <ul className={styles.tags} aria-label="Tags">{tags.map(tag => <li key={tag}>{tag}</li>)}</ul>}
		<footer>
			<small>{away !== undefined && <>{away.toLocaleString("en", { maximumFractionDigits: 1 })} ly away · </>}Added <Ago time={bookmark.added_at_unix} /></small>
			{system_address && <Link to="/explorer" search={explorerSearch({ system_address, coords: position ?? undefined }) as never} aria-label={`Show ${title} on the galaxy map`}>On the map</Link>}
		</footer>
	</article>;
}

const tagProblem = (tags: readonly string[]) => tags.some(tag => [...tag].length > limits.tag) ? `A tag can have ${limits.tag} letters.`
	: tags.length > limits.tags ? `A bookmark can have ${limits.tags} tags.` : undefined;

const isIn = (list: readonly string[], tag: string) => list.some(own => own.toLowerCase() === tag.toLowerCase());

/** What somebody typed into a field, and what it had when they began. A field that nobody touched shows the bookmark as it is now. */
interface Typed<Value, Was = Value> { value: Value; was: Was }
type Draft = { [Field in keyof Own]?: Typed<Own[Field]> } & { tags?: Typed<string, readonly string[]> };

function Edit({ bookmark, isGone, tags: known, bookmarks, close }: { bookmark: Bookmark; isGone: boolean; tags: readonly string[]; bookmarks: Bookmarks; close: () => void }) {
	const [draft, setDraft] = useState<Draft>({}), [saving, setSaving] = useState(false);
	const text = draft.tags?.value ?? bookmark.tags.join(", ");
	const own: Own = { title: plain(draft.title?.value ?? bookmark.title), note: plain(draft.note?.value ?? bookmark.note), color: draft.color?.value ?? bookmark.color };
	const isTyped = (field: keyof Own) => draft[field] !== undefined && own[field] !== draft[field].was;
	const isElsewhere = (field: keyof Own) => isTyped(field) && bookmark[field] !== draft[field]!.was && bookmark[field] !== own[field];
	const tags = readTags(text), problem = tagProblem(tags);
	const form = useRef<HTMLFormElement>(null);
	useEffect(() => {
		form.current?.querySelector("input")?.focus();
		form.current?.scrollIntoView?.({ block: "nearest" });
	}, []);
	const leave = () => {
		close();
		// Back to where the keyboard was, once the card is there again.
		setTimeout(() => document.querySelector<HTMLElement>(`[data-edit="${bookmark.place}"]`)?.focus());
	};
	const write = <Field extends keyof Own>(field: Field, value: Own[Field]) => { if (!saving) setDraft({ ...draft, [field]: { value, was: draft[field]?.was ?? bookmark[field] } }); };
	const writeTags = (value: string) => { if (!saving) setDraft({ ...draft, tags: { value, was: draft.tags?.was ?? bookmark.tags } }); };
	/** Nothing is saved over what somebody has not seen: they choose first. */
	const choice = (field: keyof Own, theirs: ReactNode = `“${bookmark[field]}”`) => isElsewhere(field) && <div className={styles.elsewhere} role="alert">
		<p>Changed elsewhere meanwhile: {bookmark[field] ? theirs : "it is empty now"}</p>
		<Button onClick={() => setDraft({ ...draft, [field]: undefined })}>Use that</Button>
		<Button onClick={() => setDraft({ ...draft, [field]: { value: own[field], was: bookmark[field] } })}>Keep mine</Button>
	</div>;
	async function submit(event: FormEvent) {
		event.preventDefault();
		if (saving || problem || isBlank(own.title)) return;
		const open = form.current!.querySelector<HTMLElement>("[role=alert] button");
		if (open) return open.focus();
		const typed = (["title", "note", "color"] as const).filter(field => isTyped(field) && own[field] !== bookmark[field]);
		const pick = (from: Own) => Object.fromEntries(typed.map(field => [field, from[field]])) as Partial<Own>;
		const was = draft.tags?.was ?? tags;
		const add_tags = tags.filter(tag => !isIn(was, tag)), remove_tags = was.filter(tag => !isIn(tags, tag));
		const change: Change = {
			places: [bookmark.place], ...typed.length && { ...pick(own), was: pick(bookmark) }, ...add_tags.length && { add_tags }, ...remove_tags.length && { remove_tags },
		};
		if (!isGone && Object.keys(change).length === 1) return leave();
		setSaving(true);
		const saved = await (isGone ? bookmarks.put({ ...bookmark, ...own, tags }) : bookmarks.change(change));
		setSaving(false);
		// If it was removed meanwhile, or put back with other words, the form stays and shows that.
		if (saved?.[0] && typed.every(field => saved[0]![field] === own[field])) leave();
	}
	return <form ref={form} className={classes(styles.card, styles.edit, styles[own.color])} aria-label={`Edit ${bookmark.title}`} aria-busy={saving} noValidate onSubmit={event => void submit(event)}
		onKeyDown={event => { if (event.key === "Escape") { event.preventDefault(); leave(); } }}>
		{isGone && !saving && <p role="status" className={styles.elsewhere}>This bookmark was removed elsewhere meanwhile. Save puts it back.</p>}
		<Field label="Title" problem={isBlank(own.title) ? "Give it a title." : undefined}><input type="text" value={draft.title?.value ?? bookmark.title} maxLength={limits.title} onChange={event => write("title", event.target.value)} /></Field>
		{choice("title")}
		<Field label="Note" hint={`${limits.note - (draft.note?.value ?? bookmark.note).length} letters left`}><textarea rows={3} value={draft.note?.value ?? bookmark.note} maxLength={limits.note} onChange={event => write("note", event.target.value)} /></Field>
		{choice("note")}
		<Field label="Tags" hint="With commas between them." problem={problem}><input type="text" value={text} onChange={event => writeTags(event.target.value)} /></Field>
		{known.length > 0 && <Chips label="Your tags">{known.slice(0, 12).map(tag => <Chip key={tag} pressed={isIn(tags, tag)}
			onClick={() => writeTags((isIn(tags, tag) ? tags.filter(own => !isIn([own], tag)) : [...tags, tag]).join(", "))}>{tag}</Chip>)}</Chips>}
		<fieldset className={styles.colors}><legend>Color on the map</legend>{colors.map(one => <label key={one} className={styles[one]} title={one}>
			<input type="radio" name="color" value={one} checked={own.color === one} onChange={() => write("color", one)} aria-label={one} /><Icon name="bookmark" /></label>)}</fieldset>
		{choice("color", bookmark.color)}
		<div className={styles.actions}><Button type="submit" look="primary">{saving ? "Saving…" : "Save"}</Button><Button onClick={leave}>Cancel</Button></div>
	</form>;
}
