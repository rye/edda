import { expect, test } from "bun:test";
import { lifts } from "../src/next/ui/lanes";

test("a card begins below the one above it, whatever is open beside it", () => {
	// The first of three columns has an open card. The longest column is 900 + 300 + 350 of 900 + 450 + 350.
	expect(lifts([900, 400, 500, 300, 450, 420, 350], 3)).toEqual({ lift: [0, 0, 0, 0, 500, 400, 150], spare: 150 });
	// Two columns: 900 + 300 beside 400 + 450.
	expect(lifts([900, 400, 300, 450], 2)).toEqual({ lift: [0, 0, 0, 500], spare: 150 });
});

test("nothing moves in one row or one column, or between cards of the same height", () => {
	expect(lifts([900, 400, 500], 3)).toEqual({ lift: [0, 0, 0], spare: 0 });
	expect(lifts([900, 400, 500], 1)).toEqual({ lift: [0, 0, 0], spare: 0 });
	expect(lifts([400, 400, 400, 400], 2)).toEqual({ lift: [0, 0, 0, 0], spare: 0 });
	expect(lifts([], 2)).toEqual({ lift: [], spare: 0 });
});
