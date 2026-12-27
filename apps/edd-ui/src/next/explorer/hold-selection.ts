/** Where people read, and may select what they read. explorer.css has the same list. */
const readable = "input, select, textarea, .explorer-panels, .explorer-about, .orr-facts, .orr-wait";

/**
 * Keeps a drag that starts on the map from selecting the text that the pointer passes over, for as long as it lasts.
 * `user-select` alone does not: Safari's engine then selects from the first text on the way.
 */
export function holdSelection({ button, target }: { button: number; target: EventTarget }) {
	// Other buttons select nothing.
	if (button !== 0 || (target as Element).closest(readable)) return;
	const view = window, page = document;
	const refuse = (event: Event) => event.preventDefault();
	// The next press also ends it, if the end of this one never arrives.
	const ends = ["pointerup", "pointercancel", "pointerdown"];
	const release = () => {
		page.removeEventListener("selectstart", refuse, true);
		for (const end of ends) view.removeEventListener(end, release, true);
	};
	page.addEventListener("selectstart", refuse, true);
	for (const end of ends) view.addEventListener(end, release, true);
}
