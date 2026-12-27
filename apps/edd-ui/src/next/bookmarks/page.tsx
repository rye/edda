// All bookmarks of a player, to find again, sort and change.
import { Link, useRouter } from "@tanstack/react-router";
import { useEffect, useMemo, useRef, useState, type FormEvent } from "react";
import { gapText, seenText } from "../explorer/commander";
import { usePageLocation } from "../page-location";
import { distance, useCommanderPlace } from "../places/api";
import { count } from "../places/names";
import { explorerSearch } from "../search-columns";
import {
	Ago, Button, ButtonLink, Chip, Chips, Choices, classes, CopyButton, Empty, ErrorNotice, Field, Hero, Icon, Loading, Panel, SystemName, Table, useChoice, useNow, type Column, type IconName,
} from "../ui";
import { colors, kindOf, limits, pageOf, readTags, type Bookmark } from "./api";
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
	const all = bookmarks.bookmarks;
	const here = useCommanderPlace(), now = useNow();
	const tags = useMemo(() => allTags(all), [all]);
	const choices = useMemo(() => [{ id: "", label: "All", count: all.length }, ...tags], [all, tags]);
	const tag = useChoice(choices, "tag");
	const [text, setText] = useState("");
	const [selected, select] = useState<ReadonlySet<string>>(new Set());
	const editing = (usePageLocation().search as { edit?: string }).edit;
	const edit = (place?: string) => void router.navigate({ to: ".", replace: true, resetScroll: false, search: ((search: object) => ({ ...search, edit: place })) as never });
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
	if (!all.length) return <Empty title="No bookmarks yet" icon="bookmark" action={<div className={styles.actions}>
		<ButtonLink look="primary" icon="orbit" to="/explorer">Open the galaxy map</ButtonLink><ButtonLink icon="search" to="/search">Search</ButtonLink></div>}>
		Press <Icon name="bookmark" label="the bookmark button" className={styles.inline} /> beside the name of a system, station, star or planet to keep it here. You can then add a note, a color and tags.</Empty>;
	const mark = (place: string) => select(new Set(selected.has(place) ? [...selected].filter(one => one !== place) : [...selected, place]));
	return <Panel title={query || tag ? `${rows.length} of ${count(all.length, "bookmark")}` : count(all.length, "bookmark")}
		note={here && <>Distances are from your last confirmed position, {here.name ?? "an unnamed system"}, {seenText(here, now)}.{here.gap && gapText}</>}>
		<div className={styles.filters}>
			<input type="search" aria-label="Find a bookmark" placeholder="Name, note or tag" value={text} onChange={event => setText(event.target.value)} />
			{tags.length > 0 && <Choices choices={choices} label="Tags" name="tag" />}
		</div>
		{chosen.length > 0 && <Selected bookmarks={bookmarks} chosen={chosen} total={rows.length} all={() => select(new Set(rows.map(({ place }) => place)))} none={() => select(new Set())} />}
		<Table label="Bookmarks" columns={columns} rows={rows} rowKey={row => row.place} sort={["added", true]} remember={arrived ? undefined : "bookmarks"}
			empty={<Empty title="Nothing matches" icon="search">Try another word, or choose All.</Empty>}
			card={row => row.place === editing ? <Edit bookmark={row} tags={tags.map(({ label }) => label)} change={bookmarks.change} close={() => edit()} />
				: <Card bookmark={row} away={position && row.position ? distance(position, row.position) : undefined} selected={selected.has(row.place)} select={() => mark(row.place)} edit={() => edit(row.place)} />} />
	</Panel>;
}

/** What can be done to several at once. */
function Selected({ bookmarks, chosen, total, all, none }: { bookmarks: Bookmarks; chosen: readonly Bookmark[]; total: number; all: () => void; none: () => void }) {
	const [text, setText] = useState("");
	const tags = readTags(text);
	const problem = tagProblem(tags) ?? (chosen.some(({ tags: own }) => readTags([...own, ...tags].join(",")).length > limits.tags) ? `A bookmark can have ${limits.tags} tags.` : undefined);
	return <form className={styles.selected} aria-label="Selected bookmarks" onSubmit={event => {
		event.preventDefault();
		if (!tags.length || problem) return;
		bookmarks.change({ places: chosen.map(({ place }) => place), add_tags: tags });
		setText("");
	}}>
		<strong role="status">{chosen.length} selected</strong>
		{chosen.length < total && <Button look="quiet" onClick={all}>Select all {total}</Button>}
		<Button look="quiet" onClick={none}>Clear</Button>
		<label>Tag <input type="text" value={text} onChange={event => setText(event.target.value)} aria-invalid={problem ? true : undefined} /></label>
		<Button type="submit" icon="plus">Add tag</Button>
		<Button icon="x" onClick={() => { bookmarks.remove(chosen); none(); }}>Remove</Button>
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

function Edit({ bookmark, tags: known, change, close }: { bookmark: Bookmark; tags: readonly string[]; change: Bookmarks["change"]; close: () => void }) {
	const [title, setTitle] = useState(bookmark.title), [note, setNote] = useState(bookmark.note), [color, setColor] = useState(bookmark.color);
	const [text, setText] = useState(bookmark.tags.join(", "));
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
	const isIn = (list: readonly string[], tag: string) => list.some(own => own.toLowerCase() === tag.toLowerCase());
	function submit(event: FormEvent) {
		event.preventDefault();
		if (problem || !title.trim()) return;
		change({
			places: [bookmark.place], title: title.trim(), note: note.trim(), color,
			add_tags: tags.filter(tag => !isIn(bookmark.tags, tag)), remove_tags: bookmark.tags.filter(tag => !isIn(tags, tag)),
		});
		leave();
	}
	return <form ref={form} className={classes(styles.card, styles.edit, styles[color])} aria-label={`Edit ${bookmark.title}`} noValidate onSubmit={submit}
		onKeyDown={event => { if (event.key === "Escape") { event.preventDefault(); leave(); } }}>
		<Field label="Title" problem={title.trim() ? undefined : "Give it a title."}><input type="text" value={title} maxLength={limits.title} onChange={event => setTitle(event.target.value)} /></Field>
		<Field label="Note" hint={`${limits.note - note.length} letters left`}><textarea rows={3} value={note} maxLength={limits.note} onChange={event => setNote(event.target.value)} /></Field>
		<Field label="Tags" hint="With commas between them." problem={problem}><input type="text" value={text} onChange={event => setText(event.target.value)} /></Field>
		{known.length > 0 && <Chips label="Your tags">{known.slice(0, 12).map(tag => <Chip key={tag} pressed={isIn(tags, tag)}
			onClick={() => setText((isIn(tags, tag) ? tags.filter(own => !isIn([own], tag)) : [...tags, tag]).join(", "))}>{tag}</Chip>)}</Chips>}
		<fieldset className={styles.colors}><legend>Color on the map</legend>{colors.map(one => <label key={one} className={styles[one]} title={one}>
			<input type="radio" name="color" value={one} checked={color === one} onChange={() => setColor(one)} aria-label={one} /><Icon name="bookmark" /></label>)}</fieldset>
		<div className={styles.actions}><Button type="submit" look="primary">Save</Button><Button onClick={leave}>Cancel</Button></div>
	</form>;
}
