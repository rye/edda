/** Two finished map images, without the grid or labels. */
export interface TileImages {
	save(slot: 0 | 1): void;
	mix(share: number): void;
	dispose(): void;
}

export const tileFadeMs = 160;
/** At most two 4K frames. Skip the effect on larger drawing buffers. */
export const maxFadePixels = 4096 * 2160;

/**
 * A batch of ready children replaces its parent quadrants in one draw.
 * Blend the resulting pixels so unchanged regions stay fixed and no extra
 * points enter the draw or picking budgets. A further batch can arrive
 * mid-fade. Start it from the current mixture, never the original parent.
 */
export class TileFade {
	private images?: TileImages;
	private view?: object;
	private signature = "";
	private start = 0;
	private raf = 0;
	private pending = false;
	private complete?: () => void;

	/** Wait for the last blend, including replacements that interrupt it. */
	whenFinished(done: () => void) {
		if (this.raf) this.complete = done;
		else done();
	}

	/** Seed the blend even when the same tiles will be drawn at higher resolution. */
	fromMotion(view: object, create: () => TileImages | undefined) {
		this.reset();
		this.view = view;
		this.signature = "motion";
		this.images = create();
		this.images?.save(0);
	}

	constructor(private readonly clock: Pick<Window, "requestAnimationFrame" | "cancelAnimationFrame"> = window) {}

	/** Called before drawing over the previous map. A new view cancels history. */
	before(view: object | undefined, signature: string, now: number) {
		if (!view || view !== this.view) this.reset();
		this.view = view;
		if (this.raf && signature !== this.signature) {
			this.clock.cancelAnimationFrame(this.raf);
			this.raf = 0;
			this.images!.mix(this.share(now));
			this.images!.save(0);
		}
	}

	/** Capture only while waiting for tiles, or for the last replacement. */
	after(signature: string, pending: boolean, create: () => TileImages | undefined, now = performance.now()) {
		if (!this.view) return;
		this.pending = pending;
		if (pending) this.complete = undefined;
		if (this.raf) {
			// A redraw of the same tiles must not restart the fade.
			this.images!.mix(this.share(now));
		} else if (this.images && this.signature !== signature) {
			this.images.save(1);
			this.start = now;
			this.images.mix(0);
			this.raf = this.clock.requestAnimationFrame(this.tick);
		} else if (pending) {
			this.images ??= create();
			this.images?.save(0);
		} else this.reset();
		this.signature = signature;
	}

	private share(now: number) {
		const t = Math.max(0, Math.min(1, (now - this.start) / tileFadeMs));
		return t * (2 - t);
	}

	private tick = (now: number) => {
		this.raf = 0;
		const share = this.share(now);
		this.images!.mix(share);
		if (share < 1) this.raf = this.clock.requestAnimationFrame(this.tick);
		else if (this.pending) this.images!.save(0);
		else {
			const done = this.complete;
			this.reset();
			done?.();
		}
	};

	reset() {
		if (this.raf) this.clock.cancelAnimationFrame(this.raf);
		this.raf = 0;
		this.images?.dispose();
		this.images = undefined;
		this.view = undefined;
		this.complete = undefined;
	}
}

export function canvasTileImages(ctx: CanvasRenderingContext2D): TileImages | undefined {
	const { width, height } = ctx.canvas;
	const buffers = [document.createElement("canvas"), document.createElement("canvas")];
	for (const canvas of buffers) {
		canvas.width = width;
		canvas.height = height;
	}
	const contexts = buffers.map(canvas => canvas.getContext("2d"));
	if (!contexts[0] || !contexts[1]) return;
	return {
		save: slot => contexts[slot]!.drawImage(ctx.canvas, 0, 0),
		mix(share) {
			ctx.drawImage(buffers[0], 0, 0);
			ctx.globalAlpha = share;
			ctx.drawImage(buffers[1], 0, 0);
			ctx.globalAlpha = 1;
		},
		dispose() {
			for (const canvas of buffers) canvas.width = 0;
		},
	};
}
