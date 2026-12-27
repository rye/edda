// What the search bar can look for.
export const categories = [
	{ id: "all", label: "Everything", one: "result", many: "results" },
	{ id: "bookmarks", label: "Bookmarks", one: "bookmark", many: "bookmarks" },
	{ id: "systems", label: "Systems", one: "system", many: "systems" },
	{ id: "stations", label: "Stations", one: "station", many: "stations" },
	{ id: "bodies", label: "Bodies", one: "body", many: "bodies" },
	{ id: "commodities", label: "Commodities", one: "commodity search", many: "commodity searches" },
	{ id: "materials", label: "Materials", one: "material shortcut", many: "material shortcuts" },
	{ id: "modules", label: "Modules", one: "module search", many: "module searches" },
	{ id: "ships", label: "Ships", one: "ship search", many: "ship searches" },
	{ id: "engineers", label: "Engineers", one: "engineer", many: "engineers" },
	{ id: "services", label: "Station services", one: "service search", many: "service searches" },
] as const;

export type Category = typeof categories[number]["id"];
export const categoryOf = (id: Category) => categories.find(category => category.id === id)!;

/** What the bar holds: the text, and filters by the keys that the Search page has for them, with the center under `system`. */
export interface Find {
	text: string;
	category: Category;
	filters: Readonly<Record<string, string>>;
}
export const nothing: Find = { text: "", category: "all", filters: {} };
/** How many choices narrow the search, apart from the text. */
export const chosen = ({ category, filters }: Find) => (category === "all" ? 0 : 1) + Object.keys(filters).length;
