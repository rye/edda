// Made-up bookmarks, near the made-up systems.
import { bodyPlace, edited, isStale, stationPlace, systemPlace, type Bookmark, type Change, type Place } from "../src/next/bookmarks/api";

const days = (some: number) => Math.floor(Date.now() / 1000 - some * 86_400);
const home = { address: "7207301546731", name: "Velloran Reach", position: [412.5, -38.25, 1907.75] };
const near = (index: number, name: string, position: number[]) => ({ address: String(7207301546800 + index), name, position });
const bookmark = (place: Place, rest: Partial<Bookmark>, age: number): Bookmark => ({ ...place, title: place.name, note: "", color: "blue", tags: [], added_at_unix: days(age), ...rest });

/** The newest first, as the API has them. */
export const someBookmarks: Bookmark[] = [
	bookmark(stationPlace("3700000099", "K7X-B2Q"), { title: "Friend’s carrier", color: "red" }, .1),
	bookmark(systemPlace(near(3, "Synthuea VK-D c13-7", [505, -60.1, 1822.9])), { title: "Black hole with a very long name to keep in mind for the next trip", color: "purple" }, 1),
	bookmark(stationPlace("3700000004", "Kestrel Yard", near(2, "Tarn Ossuary", [450.7, -44, 1935.3])), { color: "orange", tags: ["Farm"] }, 3),
	bookmark(bodyPlace(near(1, "Oshann Drift", [380.2, -20.5, 1880.1]), 7, "Oshann Drift 2 a"), { title: "Selenium field", note: "Crashed ship at the edge of the crater.\nBring the small buggy.", color: "yellow", tags: ["Raw materials", "Farm"] }, 12),
	bookmark(systemPlace(home), { title: "Home", note: "Large pads close to the star.", color: "green", tags: ["Home"] }, 40),
];
/** One in each of these places. */
export const bookmarksNear = (places: readonly number[][]) => places.map((position, index) =>
	bookmark(systemPlace(near(500 + index, `Kept place ${index + 1}`, position)), { color: (["blue", "red", "green", "purple"] as const)[index % 4] }, index));
/** So many in one view, for a look at how the map copes. */
export const manyBookmarks = (most: number): Bookmark[] => Array.from({ length: most }, (_, index) => {
	const angle = index * 2.399963, far = 30 * Math.sqrt(index);
	return bookmark(systemPlace(near(1000 + index, `Marked ${index + 1}`, [412.5 + far * Math.cos(angle), -38.25 + index % 41 - 20, 1907.75 + far * Math.sin(angle)])),
		{ color: (["blue", "green", "yellow", "orange", "red", "purple"] as const)[index % 6] }, index);
});

/** A server that keeps them for as long as it runs, for the account that is signed in. */
export function bookmarkServer(first: readonly Bookmark[] = someBookmarks, most = 1000, account = "1") {
	let bookmarks = [...first];
	return (path: string, method = "GET", body: Record<string, unknown> = {}): { status: number; body: unknown } | undefined => {
		if (!path.startsWith("/v1/dashboard/bookmarks")) return undefined;
		if (method === "GET") return { status: 200, body: { kept: "account", account, most, bookmarks } };
		const { account: named, ...change } = body, refused = (error: string) => ({ status: 409, body: { error } });
		if (named !== account) return refused("other_account");
		const isRemoval = path.endsWith("/remove"), added = body.bookmarks as Bookmark[] | undefined;
		const places = added?.map(({ place }) => place) ?? body.places as string[];
		const about = (list: Bookmark[]) => list.filter(({ place }) => places.includes(place));
		if (method === "PATCH" && about(bookmarks).some(bookmark => isStale(bookmark, change as unknown as Change))) return refused("changed_elsewhere");
		const next = edited(bookmarks, isRemoval ? { remove: places } : added ? { add: added } : { change: change as unknown as Change });
		if (next.length > most) return refused("too_many_bookmarks");
		const answer = about(isRemoval ? bookmarks : next);
		bookmarks = next;
		return { status: 200, body: { bookmarks: answer } };
	};
}
