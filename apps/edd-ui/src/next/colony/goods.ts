/** Which construction goods the market of a port will likely sell. */
import type { Economy } from "./buildings";
import type { Forecast } from "./economy";
import { goods, type Good } from "./materials";

/**
 * "Likely" goods come from the two strongest economies. Since a patch in August 2025 the other
 * economies of the same market no longer use those up. "Maybe" goods come from a weaker one, or
 * sources disagree about them.
 */
export interface Sold { good: Good; from: Economy; likely: boolean }

/** Below this a market is too weak to count on. A single weak link is 0.05. */
const enough = 0.3;

export function sells({ port, mix }: Forecast): Sold[] {
	return goods.flatMap(good => {
		const sellers = (sure: boolean) => mix.filter(({ economy, strength }, place) => strength >= enough && (!sure || place < 2)
			&& good.from.some(from => from.economy === economy && (!from.only || from.only === port.building.place) && !(sure && from.unsure)));
		const [likely] = sellers(true), from = likely ?? sellers(false)[0];
		return from ? [{ good, from: from.economy, likely: likely !== undefined }] : [];
	});
}
/** Outposts that open without a commodity market. */
const closed = ["pirate_outpost", "scientific_outpost", "military_outpost"];
/** What opens the markets of all those in the system, and what only that of the port it links to. */
const opensAll = ["space_bar", "tourist_installation", "outpost_hub"], opensOne = ["communications", "relay"];
/** What has to be built before the port sells anything, or undefined if nothing is missing. One source says it of the planetary one, too. */
export function marketNeeds({ port }: Pick<Forecast, "port">, built: readonly { building: { id: string }; body: number }[]) {
	const { id } = port.building, unsure = id === "scientific_surface_outpost";
	if (!closed.includes(id) && !unsure || built.some(({ building, body }) => opensAll.includes(building.id) || body === port.body && opensOne.includes(building.id))) return;
	return `${unsure ? "One source says that it opens" : "It opens"} without a commodity market. A Space Bar, Tourist Installation or Outpost Hub anywhere in the system brings one, or a Communications or Relay Station at the same body.`;
}
