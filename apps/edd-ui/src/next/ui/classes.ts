/** Nobody knows this value: it is missing, an empty text, or the result of arithmetic with something missing. */
export const isUnknown = (value: unknown) => value == null || value === "" || typeof value === "number" && !Number.isFinite(value);

/** Joins class names, without the ones that do not apply. */
export const classes = (...names: (string | false | undefined)[]) => names.filter(Boolean).join(" ") || undefined;
