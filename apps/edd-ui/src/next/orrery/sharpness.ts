/**
 * How sharp the orrery is drawn while something in it moves. A graphics card that can't keep up gets fewer pixels, and as
 * soon as nothing moves, everything is drawn in full again. The names are on a canvas of their own and stay sharp.
 */

/** Of the width and the height, the sharpest first. */
export const sharpnesses = [1, 0.8, 0.65] as const;
const last = sharpnesses.length - 1;
/** Milliseconds that a picture may take. Sixty pictures a second leave 17. */
const slow = 20;
/** It only gets sharper if that should take less than this, so that it doesn't go back and forth. */
const quick = 12;
/** Pictures that don't count: the first ones, those right after a change, and those after fewer pixels were no help. */
const opening = 10, settling = 2, hopeless = 600;
/** Pictures that have to agree before it gets coarser, and before it gets sharper. */
const few = 12, many = 30, most = 480;

const middle = (times: readonly number[]) => times.toSorted((one, other) => one - other)[times.length >> 1]!;

export class Sharpness {
	private step = 0;
	private skip = opening;
	private times: number[] = [];
	private patience = many;
	private raised = false;
	/** What a picture in full took before it got coarser. */
	private before = Infinity;

	/** For a picture in which something moves. */
	get share() {
		return sharpnesses[this.step]!;
	}

	/** Takes note of how many milliseconds such a picture took. */
	note(ms: number, share: number) {
		if (share !== this.share) return;
		if (this.skip > 0) return void this.skip--;
		const { times, step } = this;
		times.push(ms);
		// The middle one, because a single picture that takes long says nothing.
		const now = middle(times.slice(-few));
		if (times.length >= few && now > slow) {
			if (step < last) {
				if (!step) this.before = now;
				// It was too much for it once, so the next try has to wait longer.
				if (this.raised) this.patience = Math.min(most, this.patience * 2);
				this.change(now > 2 * slow ? last : step + 1, false);
			// Something else holds it up.
			} else if (now > 0.8 * this.before) this.change(0, false, hopeless);
			return;
		}
		if (times.length < this.patience) return;
		if (step && middle(times) * (sharpnesses[step - 1]! / this.share) ** 2 < quick) return this.change(step - 1, true);
		times.shift();
	}

	private change(step: number, raised: boolean, skip = settling) {
		Object.assign(this, { step, raised, skip, times: [] });
	}
}
