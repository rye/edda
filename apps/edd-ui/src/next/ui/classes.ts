/** Joins class names, without the ones that do not apply. */
export const classes = (...names: (string | false | undefined)[]) => names.filter(Boolean).join(" ") || undefined;
