/** How long a still view may wait for its tiles before the map says so. */
export const slowTileMs = 8000;

/** What the map says about tiles it is missing, or undefined while loading goes as usual. */
export function tileNotice(trouble: "retrying" | "failed" | undefined, slow: boolean) {
	if (trouble === "retrying") return "Some map tiles failed to load. Retrying. Parts of the map may lack detail until then.";
	if (trouble === "failed") return "Some map tiles could not be read. Parts of the map lack detail.";
	return slow ? "Map tiles are still loading. Parts of the map may lack detail until they arrive." : undefined;
}
