/**
 * Which building gives its economy to which port, by the rules that came with Trailblazers Update 3:
 * strong links at the same body, weak links between bodies, and none from one facility to another.
 */
import { isPort, type Building } from "./buildings";

/** A building at a body. They are listed in the order in which they are finished. */
export interface Placed { id: string; name: string; building: Building; body: number }
export interface Links {
	/** Those at the same body that link to this port, with the ports among them that pass on links of their own. */
	strong: { from: Placed; /** The port that passes this link on. */ over?: Placed }[];
	weak: Placed[];
}

/** The port at a body that takes the links: that of the highest tier, and among those the first. */
const main = (ports: readonly Placed[]) => ports.reduce<Placed | undefined>((best, port) => !best || port.building.tier > best.building.tier ? port : best, undefined);

/** The links of every port that takes any. Ports that stand beside a better one only give theirs. */
export function linksOf(placed: readonly Placed[]): Map<string, Links> {
	const bodies = new Map<number, Placed[]>();
	for (const one of placed) bodies.set(one.body, [...bodies.get(one.body) ?? [], one]);
	const takers = new Map<number, { ground?: Placed; orbit?: Placed }>();
	for (const [body, here] of bodies) {
		const ports = here.filter(({ building }) => isPort(building));
		takers.set(body, { ground: main(ports.filter(({ building }) => building.place === "surface")), orbit: main(ports.filter(({ building }) => building.place === "orbit")) });
	}
	const isTaker = (one: Placed) => { const { ground, orbit } = takers.get(one.body)!; return one === ground || one === orbit; };
	const links = new Map<string, Links>();
	for (const [body, { ground, orbit }] of takers) {
		const others = bodies.get(body)!.filter(one => !isTaker(one));
		const weak = placed.filter(one => one.body !== body && !isTaker(one));
		const below = others.filter(({ building }) => building.place === "surface"), above = others.filter(({ building }) => building.place === "orbit");
		// The port on the ground takes what is on the ground. Without one in orbit it takes everything.
		if (ground) links.set(ground.id, { strong: (orbit ? below : others).map(from => ({ from })), weak });
		if (orbit) links.set(orbit.id, {
			strong: ground ? [...above.map(from => ({ from })), { from: ground }, ...below.map(from => ({ from, over: ground }))] : others.map(from => ({ from })), weak,
		});
	}
	return links;
}
