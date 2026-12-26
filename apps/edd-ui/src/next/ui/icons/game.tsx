/**
 * Icons for things in the game: material grades and kinds, and ranks. They are Eddington's own
 * drawings, not the game's. Each gets its meaning from its shape, so none needs its color.
 */
import { useId, type ReactNode } from "react";
import { classes } from "../classes";
import styles from "./game.module.css";

interface Props { size?: string | number; className?: string }

/** Decoration if `label` is null, because the text beside the icon says the same. */
const Drawing = ({ label, box, size = "1.35em", className, children }: Props & { label: string | null; box: string; children: ReactNode }) =>
	<svg className={classes(styles.icon, className)} viewBox={box} width={size} height={size} fill="none" stroke="currentColor" strokeLinejoin="round" strokeLinecap="round"
		role={label === null ? undefined : "img"} aria-label={label ?? undefined} aria-hidden={label === null || undefined}>{children}</svg>;

const polar = (radius: number, degrees: number) => {
	const angle = (degrees - 90) * Math.PI / 180;
	return [Number((radius * Math.cos(angle)).toFixed(2)), Number((radius * Math.sin(angle)).toFixed(2))] as const;
};
const hexagon = (radius: number) => `M${[0, 60, 120, 180, 240, 300].map(angle => polar(radius, angle).join(" ")).join("L")}Z`;
/** One of the three faces of a hexagon that looks like a cube. */
const face = (radius: number, index: number) =>
	`M0 0L${[-60, 0, 60].map(turn => polar(radius, index * 120 + turn).join(" ")).join("L")}Z`;

export const materialGrades = ["Very common", "Common", "Standard", "Rare", "Very rare"] as const;
export type Grade = 1 | 2 | 3 | 4 | 5;

/** Grades 1 to 3 fill the faces of a cube, 4 puts the cube in a ring, and 5 gives the ring points. */
export function MaterialGrade({ grade, label = `Grade ${grade}, ${materialGrades[grade - 1].toLowerCase()}`, ...rest }: Props & { grade: Grade; label?: string | null }) {
	const cube = grade > 3 ? 5.6 : 8.6;
	return <Drawing {...rest} label={label} box="-12 -12 24 24" className={classes(styles.grade, styles[`grade${grade}`], rest.className)}>
		{grade < 4 && <path d={hexagon(10.2)} strokeWidth="1.5" />}
		{grade > 3 && <path d={hexagon(grade === 5 ? 8.8 : 10.2)} strokeWidth={grade === 5 ? 1.8 : 1.7} />}
		{grade === 5 && [0, 60, 120, 180, 240, 300].map(angle => <path key={angle} fill="currentColor" stroke="none"
			d={`M${polar(12, angle).join(" ")}L${polar(8.4, angle - 17).join(" ")}L${polar(8.4, angle + 17).join(" ")}Z`} />)}
		{[1, 2, 0].slice(0, Math.min(3, grade)).map(index => <path key={index} d={face(cube, index)} fill="currentColor" stroke="var(--icon-gap, var(--panel))" strokeWidth="1.3" />)}
	</Drawing>;
}

export const materialKinds = { raw: "Raw", encoded: "Encoded", manufactured: "Manufactured" } as const;
export type Kind = keyof typeof materialKinds;

const kinds: Record<Kind, ReactNode> = {
	// Crystals that grow out of rock.
	raw: <><path d="M12 2.5 16 8v9H8V8Z" fill="currentColor" fillOpacity=".28" /><path d="M12 2.5V17M8 8l4 2.5L16 8M8 11l-3.5 1.5V18M16 10l3.5 2.5V18M2.5 21 5 17.5h14l2.5 3.5Z" /></>,
	// A signal between brackets.
	encoded: <><path d="M6.5 3H3v18h3.5M17.5 3H21v18h-3.5" /><path d="M7 12h1.8l1.7-5 3 10 1.7-5H17" strokeWidth="2" /></>,
	// Two plates, bolted together.
	manufactured: <><path d="M3 7.5 7.5 3H17v5.5h4v8L16.5 21H7v-5.5H3Z" fill="currentColor" fillOpacity=".28" /><path d="M7 15.5V8.5h10v7Z" /><path d="M10 12h.01M14 12h.01M12.5 5.7h.01M11.5 18.3h.01" strokeWidth="2.4" /></>,
};

export const MaterialKind = ({ kind, label = materialKinds[kind], ...rest }: Props & { kind: Kind; label?: string | null }) =>
	<Drawing {...rest} label={label} box="0 0 24 24"><g strokeWidth="1.6">{kinds[kind]}</g></Drawing>;

export const careers = {
	combat: "Combat", trade: "Trade", explorer: "Explorer", mercenary: "Mercenary", exobiologist: "Exobiologist", cqc: "CQC", empire: "Empire", federation: "Federation",
} as const;
export type Career = keyof typeof careers;

/** What each career is about, within 12 units of the center. */
const emblems: Record<Career, ReactNode> = {
	// Two shots that meet.
	combat: <path d="M-9-9-2.5-6-6-2.5ZM9-9 6-2.5 2.5-6ZM9 9 2.5 6 6 2.5ZM-9 9-6 2.5-2.5 6ZM0-2.6 2.6 0 0 2.6-2.6 0Z" />,
	// Canisters, stacked.
	trade: <path d="M-3.8-9.5h7.6v7.2h-7.6ZM-9.2.2h7.6v7.6h-7.6ZM1.6.2h7.6v7.6H1.6Z" />,
	// A star that points the way.
	explorer: <path d="M0-11 2.4-2.4 11 0 2.4 2.4 0 11-2.4 2.4-11 0-2.4-2.4Z" />,
	// A visor.
	mercenary: <path d="M-8.5-3C-8.5-8-5-10 0-10S8.5-8 8.5-3L7.3 1.5H-7.3ZM-6.5 4h13L3.5 9.5h-7Z" />,
	// A sprout.
	exobiologist: <path d="M-1.2 10V1C-7 1.5-10-2-10-8-4-8-.8-5.5 0-1.5.8-6.5 4-9.5 10-10 10-3 7 .8 1.2 1V10Z" />,
	// Two ships that circle each other.
	cqc: <path d="M-9.5-1.5C-8.5-7-3-10 2-9L1-6.2C-2-6.8-5-5.5-6-1.5L-3.5-1.5-7.5 4-11.5-1.5ZM9.5 1.5C8.5 7 3 10-2 9L-1 6.2C2 6.8 5 5.5 6 1.5L3.5 1.5 7.5-4 11.5 1.5Z" />,
	// A crown of rays.
	empire: <path d="M-10.5 7.5-9-5-4.5 0 0-10 4.5 0 9-5 10.5 7.5Z" />,
	// Columns that hold a roof.
	federation: <path d="M0-10 10.5-4.5v2.3h-21v-2.3ZM-8.5-.5h3.8V6h-3.8ZM-1.9-.5h3.8V6h-3.8ZM4.7-.5h3.8V6H4.7ZM-10.5 7.5h21v2.3h-21Z" />,
};

/** The plate behind the emblem, within 36 units of the center. Its outline alone tells the careers apart. */
const plates: Record<Career, string> = {
	combat: "M0-35 11-22 28-27 24-9 35 5 19 13 13 31 0 23-13 31-19 13-35 5-24-9-28-27-11-22Z",
	trade: hexagon(34),
	explorer: [0, 90, 180, 270].map(turn => `${turn ? "L" : "M"}${polar(37, turn).join(" ")}L${polar(29, turn + 16).join(" ")}A29 29 0 0 1 ${polar(29, turn + 74).join(" ")}`).join("") + "Z",
	mercenary: "M-26-29H26L33-9 24 16 0 35-24 16-33-9Z",
	exobiologist: `M${polar(25, 30).join(" ")}` + [90, 150, 210, 270, 330, 390].map(angle => `A14 14 0 0 1 ${polar(25, angle).join(" ")}`).join("") + "Z",
	cqc: `M${[36, 25, 36, 25, 36, 25].map((radius, index) => polar(radius, index * 60).join(" ")).join("L")}Z`,
	empire: "M0-37 22-24 31 2 15 23 0 37-15 23-31 2-22-24Z",
	federation: "M-16-32H16L32-16V16L16 32H-16L-32 16V-16Z",
};

/** The rank that completes the ring. Pilots have five more after it. */
const complete = (career: Career) => career === "empire" || career === "federation" ? 14 : 8;

const arc = (radius: number, from: number, to: number) =>
	`M${polar(radius, from).join(" ")}A${radius} ${radius} 0 ${to - from > 180 ? 1 : 0} 1 ${polar(radius, to).join(" ")}`;
/** Rays from behind the ring, long and short in turn. */
const rays = `M${Array.from({ length: 48 }, (_, index) => polar(index % 2 ? 43 : index % 4 ? 47.5 : 50, index * 7.5).join(" ")).join("L")}Z`;

/**
 * An insignia that gains detail with the rank, which counts from 0. Each career has a plate and a
 * color. Each rank lights one more part of the ring and makes the plate brighter, halfway the plate
 * gets a second edge, and the last one closes the ring and gives it rays. The five ranks that pilots
 * can reach after that are studs on the ring.
 */
export function Rank({ career, rank, label, size = "3rem", className }: Props & {
	career: Career;
	/** Null if it is unknown, which draws only outlines. */
	rank: number | null;
	/** The name of the rank, such as "Expert". */
	label: string;
}) {
	const id = useId(), last = complete(career);
	const lit = Math.min(last, rank ?? 0), beyond = Math.max(0, Math.min(5, (rank ?? 0) - last));
	const step = 360 / last, gap = last > 8 ? 6 : 8, closed = lit === last;
	return <Drawing label={`${careers[career]}: ${label}`} box="-51 -51 102 102" size={size} className={classes(styles.rank, styles[career], className)}>
		<defs>
			<linearGradient id={`${id}plate`} x2="0" y2="1"><stop className={styles.tone} stopOpacity={.2 + .45 * lit / last} /><stop offset="1" className={styles.tone} stopOpacity=".05" /></linearGradient>
			<linearGradient id={`${id}emblem`} x2="0" y2="1"><stop className={styles.light} /><stop offset=".75" className={styles.tone} /></linearGradient>
		</defs>
		{closed && <path d={rays} fill="currentColor" fillOpacity=".55" stroke="none" />}
		{closed && <circle r="43" fill="var(--icon-gap, var(--panel))" stroke="none" />}
		{rank === null
			? <><path d={plates[career]} strokeWidth="2" strokeDasharray="4 4" opacity=".6" /><g transform="scale(1.6)" strokeWidth="1.1" opacity=".6">{emblems[career]}</g></>
			: <>
				<path d={plates[career]} fill={`url(#${id}plate)`} strokeWidth="2.4" />
				{lit * 2 >= last && <path d={plates[career]} transform="scale(.86)" strokeWidth="1.2" opacity=".55" />}
				<g transform="scale(1.6)" fill={`url(#${id}emblem)`} stroke="var(--icon-gap, var(--panel))" strokeWidth="1.6" paintOrder="stroke">{emblems[career]}</g>
				<g strokeWidth="5" strokeLinecap="butt">
					{closed ? <circle r="43" /> : Array.from({ length: last }, (_, index) => <path key={index} opacity={index < lit ? 1 : .2}
						d={arc(43, index * step + gap / 2, (index + 1) * step - gap / 2)} />)}
				</g>
			</>}
		{Array.from({ length: beyond }, (_, index) => {
			const [cx, cy] = polar(43, 180 + (index - (beyond - 1) / 2) * 17);
			return <circle key={index} cx={cx} cy={cy} r="4.6" className={styles.stud} strokeWidth="2.6" />;
		})}
	</Drawing>;
}
