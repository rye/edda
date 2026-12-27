// Matches what somebody types with a list of names: always the same result for the same text, and a bounded amount of work.

/** More text than any name has. */
const longest = 64;
const mostWords = 8;

/** Lower case, without accents, and with single spaces for everything that is no letter or digit. */
export const plainText = (text: string) => text.slice(0, longest).normalize("NFKD").replace(/\p{M}/gu, "")
	.toLowerCase().replace(/[^\p{L}\p{N}]+/gu, " ").trim();

/** How many letters may be wrong. Short words and numbers have to be right. */
const leeway = (word: string) => word.length < 4 || /\d/.test(word) ? 0 : word.length < 8 ? 1 : 2;

/** Whether at most `most` letters are missing, too many, wrong or swapped with the next. */
export function isNear(a: string, b: string, most: number): boolean {
	if (Math.abs(a.length - b.length) > most) return false;
	let before: number[] = [], last = Array.from({ length: b.length + 1 }, (_, at) => at);
	for (let i = 1; i <= a.length; i++) {
		const row = [i];
		for (let j = 1; j <= b.length; j++) {
			const wrong = a[i - 1] === b[j - 1] ? 0 : 1;
			row[j] = Math.min(last[j]! + 1, row[j - 1]! + 1, last[j - 1]! + wrong);
			if (i > 1 && j > 1 && a[i - 1] === b[j - 2] && a[i - 2] === b[j - 1]) row[j] = Math.min(row[j]!, before[j - 2]! + 1);
		}
		if (Math.min(...row) > most) return false;
		[before, last] = [last, row];
	}
	return last[b.length]! <= most;
}

/** 0 for the name itself, then its start, the start of one of its words, any part of it, and `typo`. Undefined if it is another name. */
export const typo = 4;
export function rank(query: string, name: string): number | undefined {
	const text = plainText(name);
	if (!query || !text) return undefined;
	if (text === query) return 0;
	if (text.startsWith(query)) return 1;
	if (` ${text}`.includes(` ${query}`)) return 2;
	const solid = query.replaceAll(" ", "");
	// "fuelscoop" and "type 9" are names that people write their own way.
	if (solid.length >= 3 && text.replaceAll(" ", "").includes(solid)) return 3;
	const words = text.split(" "), asked = query.split(" ").slice(0, mostWords);
	const close = asked.every(word => {
		const most = leeway(word);
		return words.some(other => other.startsWith(word) || most > 0 && other.length >= 3 && (isNear(word, other, most) || isNear(word, other.slice(0, word.length), most)));
	});
	return close ? typo : undefined;
}

export interface Hit<Item> { item: Item; rank: number }

/** The best first, and by name if they are as good. Guesses at a typo count only if nothing matches as written. */
export function matches<Item>(query: string, items: readonly Item[], name: (item: Item) => string | readonly string[]): Hit<Item>[] {
	const hits = items.flatMap(item => {
		const ranks = [name(item)].flat().map(one => rank(query, one)).filter(one => one !== undefined);
		return ranks.length ? [{ item, rank: Math.min(...ranks), name: [name(item)].flat()[0]! }] : [];
	});
	const exact = hits.some(hit => hit.rank < typo);
	return hits.filter(hit => !exact || hit.rank < typo).sort((a, b) => a.rank - b.rank || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
}
