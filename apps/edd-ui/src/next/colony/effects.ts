/** What all buildings do to the system together. */
import { isPort, type Building, type Effects } from "./buildings";
import { isLarge } from "./points";

/**
 * The first port counts more than its list says, and everything after it less. Frontier's notes don't
 * say whether that includes losses. The other planners scale them, too, and so does this one.
 */
const first: Effects = { security: 1.4, technology: 1.2, wealth: 1.4, living: 1.4, development: 1.4 };
const later: Effects = { security: 0.9, technology: 0.75, wealth: 0.75, living: 0.8, development: 0.9 };

/** With this much technology a large port gets a shipyard and outfitting. A system with a single one has at least this, by the patch notes of May 2025. */
export const shipyardTechnology = 35;

/** `primary` is the place of the first port in the list, or -1 if it isn't there. `outside` counts the large ports that aren't in the list. */
export function totalEffects(buildings: readonly Building[], primary = buildings.findIndex(isPort), outside = 0): Effects {
	const total: Effects = { security: 0, technology: 0, wealth: 0, living: 0, development: 0 };
	buildings.forEach(({ effects }, index) => {
		for (const key of Object.keys(total) as (keyof Effects)[]) total[key] += effects[key] * (index === primary ? first : later)[key];
	});
	for (const key of Object.keys(total) as (keyof Effects)[]) total[key] = Math.round(total[key] * 10) / 10;
	if (buildings.filter(isLarge).length + outside === 1) total.technology = Math.max(shipyardTechnology, total.technology);
	return total;
}
