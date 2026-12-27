/** The land of Earth in a few hundred points, as a small map. Only the orrery needs it. */

export const earthWidth = 512, earthHeight = 256;
/**
 * One text for each continent or island, on a grid of 1.5 degrees from the south pole at 180 degrees west. The first
 * four letters are where it starts, and each pair after that is a step to the east and to the north. The outlines are
 * simplified from those of Natural Earth, which are in the public domain. Islands smaller than Sri Lanka
 * are missing, and so are narrow straits.
 */
const outlines = "W+_)SNKLZNQLTP[KZNNJDLJHMRTRKLKOMLFNIKRMMKFIOJLNNQKNNOKMRMKLPJJJHLPIKLKQMKQIKRMTLNLRGJMJMLJWMNKQFOKPPJQPPKKJFKHZNLMPTBPMRONMLJHHOGJKOKHHHMJYOSKTNQKPEMISNUUWXOOLTKOPWMOQHNMPSPTNJPPPKLKOMJJNNKHTQKMLISJMKIIONRSNLQVROPOLTNQQQOINQQLOHGLQKMMP[TYLNMINQMRONPPLWQTLLPRPNIPSOLQONORO!<)0)ILQJDLPMKM[LbOIPaSeNSOQMXQXMOKZRcMXOfJIKPLJMZLNJ(N(N(N(N(N(NCNORfMGOKPUNFQlPWMLPaMSONQ!7(](PMQOOMEJOKUMPKPRMRTMOLPOTIGLKLRPNLQNGLJJNOOLJKNJLQFMMJOLTOMKQMNKPMQNQPNLOPTMQKRMNKULRKKJMHILJHKNOLILOMIFKONRPQLMQ_JPKUQTMQLMJRCQFWRHEYNUGTEPKLOPDISQKNKPRPIORNKPQORO[LTOcLOQ!^(A)TFLFLMJOLPMMOPMMKPELLNMVSPQRPMPQQMMLQLPS!A*b(RMGN[MIMNKIKQNBKLJJOKRPPLMPOIQDPUQ!\\)E)OMPORLRJJPMMKNNPKOMOOOLN!Y+F)LJJONPNOSROM!:*a)SNDLKLHNQOMPQNHO!N)A)LFLNOTQQ!W+D(GVSJ!7*^)XMUKLLLOOKFPQPDP!]*R)KKJONLMORPRR!Z+F)KMOMOOMMOKMPMLNR!3(^)RMOORKDNPOIO!c(:(PMONLKNOMONOMP!b+8)OMMMLLLN!C*\\(OMKMKOMNOOMN!8+M)RMKMKPLN!X(C)POQLGOOO!Z)L(OMMMPMNMKP![(I(NLLOMNQP!^)8)PNNLLN!E*Y)MMPNMMQLNMJMOOLOOOONLPOO!D+W)MMMOONNOPONM!^(T)OONMMNMMMNMNOOOO!S*H(MONPPL";
/** Where it is dry: the longitude and the latitude in degrees, how far it reaches both ways, and how dry it is. */
const deserts = [
	[4, 23, 26, 11, 1], [24, 23, 16, 11, 1], [46, 24, 14, 11, 1], [60, 32, 13, 9, 0.8], [72, 28, 7, 6, 0.6], [62, 43, 17, 7, 0.65], [84, 39, 13, 6, 0.9], [103, 42, 14, 6, 0.8], [88, 33, 13, 5, 0.6],
	[132, -25, 18, 9, 1], [120, -24, 9, 7, 0.8], [18, -25, 8, 9, 0.8], [47, 6, 6, 7, 0.7], [-111, 33, 9, 10, 0.75], [-104, 40, 7, 9, 0.4], [-70, -22, 4, 11, 0.9], [-68, -43, 6, 10, 0.7],
] as const;
/** Ice that is not only there for the latitude. */
const glaciers = [[-41, 73, 17, 13], [0, -90, 720, 24]] as const;

export type Outline = readonly (readonly [longitude: number, latitude: number])[];
export const earthOutlines = (): Outline[] => outlines.split("!").map(text => {
	const at = (index: number) => text.charCodeAt(index);
	let x = (at(0) - 40) * 4 + at(1) - 40, y = (at(2) - 40) * 2 + at(3) - 40;
	const points: [number, number][] = [[x, y]];
	for (let index = 4; index < text.length; index += 2) points.push([x += at(index) - 78, y += at(index + 1) - 78]);
	return points.map(([x, y]) => [x * 1.5 - 180, y * 1.5 - 90]);
});

/** From the south pole up, with land, desert and ice as red, green and blue. Coasts go over a few points of it, so that the shader can fray them. */
function drawMap(): Uint8Array {
	const land = new Float32Array(earthWidth * earthHeight), map = new Uint8Array(earthWidth * earthHeight * 4);
	for (const outline of earthOutlines()) {
		const high = outline.map(([, y]) => y);
		// Making the coasts soft takes more from a small island, which would be gone.
		const weight = Math.max(...high) - Math.min(...high) < 13 ? 1.7 : 1;
		for (let row = 0; row < earthHeight; row++) {
			const latitude = (row + 0.5) * 180 / earthHeight - 90, crossed: number[] = [];
			outline.forEach(([x, y], index) => {
				const [toX, toY] = outline[(index + 1) % outline.length]!;
				if (y > latitude !== toY > latitude) crossed.push((x + (toX - x) * (latitude - y) / (toY - y) + 180) * earthWidth / 360);
			});
			crossed.sort((one, other) => one - other);
			for (let pair = 0; pair + 1 < crossed.length; pair += 2) land.fill(weight, row * earthWidth + Math.round(crossed[pair]!), row * earthWidth + Math.round(crossed[pair + 1]!));
		}
	}
	// The grid ends short of 180 degrees.
	land.fill(1, 0, earthWidth * 8);
	const reach = 2, soft = (from: Float32Array, step: number) => from.map((_, index) => {
		let sum = 0;
		for (let away = -reach; away <= reach; away++) {
			const row = Math.floor(index / earthWidth) + (step > 1 ? away : 0), column = index % earthWidth + (step > 1 ? 0 : away);
			sum += from[Math.min(earthHeight - 1, Math.max(0, row)) * earthWidth + (column + earthWidth) % earthWidth]!;
		}
		return sum / (2 * reach + 1);
	});
	const coast = [1, earthWidth, 1, earthWidth].reduce(soft, land);
	for (let index = 0; index < land.length; index++) {
		const longitude = (index % earthWidth + 0.5) * 360 / earthWidth - 180, latitude = (Math.floor(index / earthWidth) + 0.5) * 180 / earthHeight - 90;
		const inside = ([x, y, wide, high]: readonly [number, number, number, number, number?]) => Math.max(0, 1 - ((longitude - x) / wide) ** 2 - ((latitude - y) / high) ** 2);
		let dry = 0, ice = 0;
		for (const one of deserts) dry = Math.max(dry, one[4] * Math.min(1, 1.25 * inside(one)));
		for (const one of glaciers) ice = Math.max(ice, Math.min(1, 3 * inside(one)));
		map.set([Math.min(1, coast[index]!) * 255, dry * 255, ice * 255, 255], index * 4);
	}
	return map;
}
let drawn: Uint8Array | undefined;
/** Drawn once, however often the graphics card has to get it. */
export const earthMap = () => drawn ??= drawMap();
