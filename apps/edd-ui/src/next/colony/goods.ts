/** Which construction goods the market of a port will likely sell. */
import type { Economy } from "./buildings";
import type { Forecast } from "./economy";
import { goods, type Good } from "./materials";

/**
 * "Likely" goods come from the two strongest economies. Since a patch in August 2025 the other
 * economies of the same market no longer use those up. "Maybe" goods come from a weaker one.
 */
export interface Sold { good: Good; from: Economy; likely: boolean }

/** Below this a market is too weak to count on. A single weak link is 0.05. */
const enough = 0.3;

export function sells({ port, mix }: Forecast): Sold[] {
	return goods.flatMap(good => {
		const place = mix.findIndex(({ economy, strength }) => strength >= enough && good.from.some(from => from.economy === economy && (!from.only || from.only === port.building.place)));
		return place < 0 ? [] : [{ good, from: mix[place]!.economy, likely: place < 2 && !good.unsure }];
	});
}
/** Outposts that open without a commodity market. */
const closed = ["pirate_outpost", "scientific_outpost", "military_outpost"];
/** What opens the markets of all those in the system, and what only that of the port it links to. */
const opensAll = ["space_bar", "tourist_installation", "outpost_hub"], opensOne = ["communications", "relay"];
/** What has to be built before the port sells anything, or undefined if nothing is missing. */
export function marketNeeds({ port }: Pick<Forecast, "port">, built: readonly { building: { id: string }; body: number }[]) {
	if (!closed.includes(port.building.id) || built.some(({ building, body }) => opensAll.includes(building.id) || body === port.body && opensOne.includes(building.id))) return;
	return "It opens without a commodity market. A Space Bar, Tourist Installation or Outpost Hub anywhere in the system brings one, or a Communications or Relay Station at the same body.";
}
