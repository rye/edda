import { classes, Icon } from "../ui";
import type { Place } from "./api";
import styles from "./bookmarks.module.css";
import { useBookmarks } from "./state";

/** Adds a place to the bookmarks, or takes it out. Shows nothing to those who can't keep any. */
export function BookmarkButton({ place }: { place: Place }) {
	const bookmarks = useBookmarks();
	if (!bookmarks) return null;
	const kept = bookmarks.byPlace.get(place.place);
	return <button type="button" className={classes(styles.button, kept && styles[kept.color])} aria-label={`Bookmark ${place.name}`} aria-pressed={Boolean(kept)}
		title={kept ? "Remove from your bookmarks" : "Add to your bookmarks"}
		// It may be in a row that does something else on a click.
		onClick={event => {
			event.stopPropagation();
			event.preventDefault();
			if (kept) bookmarks.remove([kept]);
			else bookmarks.add(place);
		}}><Icon name="bookmark" /></button>;
}
