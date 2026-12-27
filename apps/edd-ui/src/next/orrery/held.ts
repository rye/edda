/**
 * For tests that compare single pictures of the way into a system: with
 * `window.orreryHeld` there before the page's scripts run, time stands still and the
 * way goes on only by `show`. Nothing in the dashboard sets it, and no address can.
 */
export type Held = {
	/** What the clock shows. */
	time: number;
	/** Goes to a part of the way from the galaxy map, 0, to the selected system, 1. The page puts it here. */
	show?: (share: number) => void;
};

export const held = (): Held | undefined => (window as { orreryHeld?: Held }).orreryHeld;
