let loading: Promise<typeof import("./engine")> | undefined;

/**
 * The 3D view is a script of its own, which only those who look at a system load.
 * A failed load is tried again the next time.
 */
export function loadEngine() {
	loading ??= import("./engine").catch(error => {
		loading = undefined;
		throw error;
	});
	return loading;
}
