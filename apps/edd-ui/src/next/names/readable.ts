const unwrapped = (symbol: string) => symbol.trim().replace(/^\$/, "").replace(/;$/, "").replace(/_name$/i, "");

/** A journal symbol without its wrapping, in lower case: `$FedCoreComposites_Name;` is `fedcorecomposites`. */
export const plainSymbol = (symbol: string) => unwrapped(symbol).toLowerCase();

/** Words for a symbol that no catalog knows: `Future_ShipMkII` becomes "Future Ship Mk II". */
export function readableSymbol(symbol: string) {
	const words = unwrapped(symbol)
		.replace(/([a-z\d])([A-Z])/g, "$1 $2")
		.split(/[\s_]+/).filter(Boolean)
		.map(word => {
			const mark = /^mk([ivx]+)$/i.exec(word);
			return mark ? `Mk ${mark[1]!.toUpperCase()}` : word.charAt(0).toUpperCase() + word.slice(1);
		});
	return words.join(" ") || "Unknown";
}
