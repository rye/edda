import { SystemArt, type ArtPlanet } from "./ui/system-art";

const planets: ArtPlanet[] = [{ kind: "rocky_body" }, { kind: "earthlike_world" }, { kind: "high_metal_content_world" }, { kind: "gas_giant" }, { kind: "icy_body" }];
/** The system on the sign-in page. */
export const WelcomeArt = () => <SystemArt name="Eddington" planets={planets} />;
