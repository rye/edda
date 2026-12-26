/** Bun gives each class of a `*.module.css` file its own name. */
declare module "*.module.css" {
	const classes: Readonly<Record<string, string>>;
	export default classes;
}
declare module "*.css";
