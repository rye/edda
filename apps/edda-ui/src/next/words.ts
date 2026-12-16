/** Turns a name of the API such as `fleet_carrier` into words. */
export const words = (name: string) => name.charAt(0).toUpperCase() + name.slice(1).replaceAll("_", " ");
