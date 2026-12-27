// The names of powers and superpowers. They are here on their own because every page needs them for its buttons.

// Each has to be a name in POWER in edd-galaxy-model/src/vocabulary/lists.rs; a test compares them.
export const powers = [
	"aisling_duval", "archon_delaine", "arissa_lavigny_duval", "denton_patreus", "edmund_mahon", "felicia_winters", "jerome_archer",
	"li_yong_rui", "nakato_kaine", "pranav_antal", "yuri_grom", "zachary_hudson", "zemina_torval",
] as const;
/** Those of them that the game no longer has, with who came after. */
export const formerPowers: Readonly<Record<string, string>> = { zachary_hudson: "jerome_archer" };
/** The powers that can be chosen today. */
export const currentPowers = powers.filter(power => !Object.hasOwn(formerPowers, power));
/** The superpowers that the searches take; a test compares them. */
export const superpowers = ["alliance", "empire", "federation"] as const;
