/** What all buildings do to the system together. */
import { isPort, type Building, type Effects } from "./buildings";

/** The first port adds more than its list says, and everything after it adds less. Losses stay as they are. */
const first: Effects = { security: 1.4, technology: 1.2, wealth: 1.4, living: 1.4, development: 1.4 };
const later: Effects = { security: 0.9, technology: 0.75, wealth: 0.75, living: 0.8, development: 0.9 };

/** `primary` is the place of the first port in the list, or -1 if it isn't there. */
export function totalEffects(buildings: readonly Building[], primary = buildings.findIndex(isPort)): Effects {
	const total: Effects = { security: 0, technology: 0, wealth: 0, living: 0, development: 0 };
	buildings.forEach(({ effects }, index) => {
		for (const key of Object.keys(total) as (keyof Effects)[]) total[key] += effects[key] * (effects[key] < 0 ? 1 : (index === primary ? first : later)[key]);
	});
	for (const key of Object.keys(total) as (keyof Effects)[]) total[key] = Math.round(total[key] * 10) / 10;
	return total;
}
/** With this much technology a system with one large port gets a shipyard and outfitting, by the patch notes of May 2025. */
export const shipyardTechnology = 35;
