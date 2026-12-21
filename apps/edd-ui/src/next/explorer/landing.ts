/** Times are relative to the first draw of the final camera pose. */
export interface Landing {
	detail: number;
	ready: number;
	total: number;
	batches: number;
	peakPending: number;
}

/** The draw budget can cap refinement even when all wanted tiles are ready. */
export class LandingTimer {
	private view?: object;
	private start = 0;
	private detail?: number;
	private ready?: number;
	private signature = "";
	private batches = 0;
	private peak = 0;
	private finished = false;

	draw(view: object, now: number, full: boolean, signature: string, pending: number) {
		if (this.view !== view) {
			this.view = view;
			this.start = now;
			this.detail = this.ready = undefined;
			this.peak = this.batches = 0;
			this.finished = false;
		}
		if (!full || this.finished) return false;
		if (this.detail === undefined) this.detail = now - this.start;
		else if (signature !== this.signature) this.batches++;
		this.signature = signature;
		this.peak = Math.max(this.peak, pending);
		if (pending) this.ready = undefined;
		else this.ready ??= now - this.start;
		return this.ready !== undefined;
	}

	finish(view: object, now: number): Landing | undefined {
		if (this.finished || this.view !== view || this.detail === undefined || this.ready === undefined) return;
		this.finished = true;
		return {
			detail: this.detail, ready: this.ready, total: now - this.start,
			batches: this.batches, peakPending: this.peak,
		};
	}
}
