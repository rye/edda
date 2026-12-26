import { createElement } from "react";
import { lucide, type IconName } from "./icons/lucide";

export type { IconName } from "./icons/lucide";

/** A general icon, as large as the text beside it. It is decoration unless it has a `label`. */
export function Icon({ name, label, className, size = "1.2em" }: { name: IconName; label?: string; className?: string; size?: string | number }) {
	return <svg className={className} viewBox="0 0 24 24" width={size} height={size} fill="none" stroke="currentColor" strokeWidth={2}
		strokeLinecap="round" strokeLinejoin="round" role={label ? "img" : undefined} aria-label={label} aria-hidden={label ? undefined : true}>
		{lucide[name].map(([tag, attributes], index) => createElement(tag, { key: index, ...attributes }))}
	</svg>;
}
