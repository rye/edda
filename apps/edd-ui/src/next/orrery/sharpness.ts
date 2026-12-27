/**
 * How sharp the orrery is drawn while something in it moves. A graphics card that can't keep up gets fewer pixels, and as
 * soon as nothing moves, everything is drawn in full again. The names are on a canvas of their own and stay sharp.
 * All waits are in milliseconds of movement, so that a slow card doesn't wait longer than a fast one.
 */

/** Of the width and the height, the sharpest first. */
export const sharpnesses = [1, 0.8, 0.65] as const;
const last = sharpnesses.length - 1;
/** What doesn't count: the first pictures, and those right after a change. */
const opening = 400, settling = 60;
/** What a decision is about: pictures of so long, but not fewer than some. A single one that takes long says nothing. */
const span = 250, fewest = 5;
/** How long more pixels have to look cheap enough before it tries them. Longer each time that it was wrong, up to the most. */
const patience = 1_000, mostPatience = 16_000;
/** After so long with more pixels, they were no mistake. */
const proven = 3_000;
/** How long it leaves things alone if fewer pixels are no help, and how long it doesn't check that again if they are. */
const hopeless = 30_000, sure = 10_000;
/** With at least so much more in full than in the coarsest, fewer pixels are a help. */
const help = 1.25;
/** A break between two movements is not a part of either. */
const longest = 100;
/** How long a screen shows a picture for at most. */
const slowest = 36;

const middle = (times: readonly number[]) => times.toSorted((one, other) => one - other)[times.length >> 1]!;

export class Sharpness {
	private step = 0;
	/** How much longer nothing counts. */
	private quiet = opening;
	private pictures: { ms: number; gap: number; passed: number }[] = [];
	private patience = patience;
	/** How long more pixels have looked cheap enough. */
	private easy = 0;
	/** How long ago it got sharper, until that is proven. */
	private risen?: number;
	/** What a picture in full took when it was last drawn so. */
	private before = Infinity;
	/** What the coarsest one took, while it checks what one in full takes. */
	private trial?: number;
	private certain = 0;
	/** More than this is too long for a picture, and less than that is short enough. In between, everything stays as it is. */
	private slow = 20;
	private quick = 16;

	/** For a picture in which something moves. */
	get share() {
		return sharpnesses[this.step]!;
	}

	/** Takes note of how many milliseconds the screen shows a picture for. */
	screen(ms: number) {
		// Fewer than 30 a second only come from a page that is busy, and nobody needs more than 60.
		if (ms > slowest) return;
		const each = Math.max(1_000 / 60, ms);
		[this.slow, this.quick] = [1.2 * each, 0.96 * each];
	}

	/** For another system, which may be easier to draw. */
	startOver() {
		this.change(this.step, opening);
		this.patience = patience;
		this.trial = undefined;
	}

	/** Takes note of how many milliseconds the graphics card took for such a picture, and how long after the one before it came. */
	note(ms: number, gap: number, share: number) {
		if (share !== this.share) return;
		const { pictures, step } = this, passed = Math.min(gap, longest);
		this.certain -= passed;
		if (this.quiet > 0) return void (this.quiet -= passed);
		if (this.risen !== undefined && (this.risen += passed) > proven) {
			this.risen = undefined;
			this.patience = patience;
		}
		pictures.push({ ms, gap, passed });
		const length = () => pictures.reduce((sum, picture) => sum + picture.passed, 0);
		while (pictures.length > fewest && length() - pictures[0]!.passed >= span) pictures.shift();
		if (pictures.length < fewest || length() < span) return;
		const cost = this.cost();
		if (this.trial !== undefined) {
			const helps = cost > help * this.trial;
			this.before = cost;
			this.trial = undefined;
			if (cost > this.slow) this.change(helps ? last : 0, helps ? settling : hopeless);
			if (helps) this.certain = sure;
			return;
		}
		if (cost > this.slow) return this.coarser(cost);
		if (!step) return;
		this.easy = cost * (sharpnesses[step - 1]! / this.share) ** 2 < this.quick ? this.easy + passed : 0;
		if (this.easy < this.patience) return;
		this.change(step - 1);
		this.risen = 0;
	}

	/**
	 * Pictures also come late if somebody drags slowly, or if the page is busy, and a card that has little to do takes its time.
	 * It only has too much to do if both take long. The longest gap may be a break.
	 */
	private cost() {
		const gaps = this.pictures.map(({ gap }) => gap).toSorted((one, other) => one - other).slice(0, -1);
		return Math.min(middle(this.pictures.map(({ ms }) => ms)), gaps.reduce((sum, gap) => sum + gap, 0) / gaps.length);
	}

	private coarser(cost: number) {
		const { step } = this;
		this.easy = 0;
		if (step < last) {
			if (!step) this.before = cost;
			// It was too much for it a moment ago, so the next try has to wait longer.
			if (this.risen !== undefined) this.patience = Math.min(mostPatience, this.patience * 2);
			this.change(cost > 2 * this.slow ? last : step + 1);
		// Either something else holds it up, or there is more to draw than there was in full.
		} else if (cost > 0.8 * this.before && this.certain <= 0) {
			this.change(0);
			this.trial = cost;
		}
	}

	private change(step: number, quiet = settling) {
		this.step = step;
		this.quiet = quiet;
		this.easy = 0;
		this.risen = undefined;
		this.pictures = [];
	}
}
