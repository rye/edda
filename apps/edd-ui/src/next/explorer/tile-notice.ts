/** How long a still view may wait for its tiles before the map says so. */
export const slowTileMs = 8000;

/** What the map says about tiles it is missing, or undefined while loading goes as usual. */
export function tileNotice(trouble: "retrying" | "failed" | undefined, slow: boolean) {
	if (trouble === "retrying") return "Some of the map could not be loaded. Trying again…";
	if (trouble === "failed") return "Some of the map could not be loaded, so parts of it lack detail.";
	return slow ? "Still loading. Parts of the map lack detail until then." : undefined;
}
