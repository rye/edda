/** The dashboard's components. Every page is built from these; see "Components" in the README. */
export { Ago } from "./ago";
export { Planet, Star, StarField, SystemArt, planetLook, planetLooks, starClass, starColors, type ArtPlanet, type PlanetKind, type StarClass } from "./art";
export { Badge, type Tone } from "./badge";
export { Banner } from "./banner";
export { Button, ButtonLink } from "./button";
export { Choices, useChoice, type Choice } from "./choices";
export { CopyButton, SystemName } from "./copy";
export { Chip, ChipLink, Chips, Field, Has } from "./field";
export { Hero } from "./hero";
export { Icon, type IconName } from "./icon";
export { MaterialGrade, MaterialKind, Rank, careers, materialGrades, materialKinds, type Career, type Grade, type Kind } from "./icons/game";
export { StationIcon } from "./icons/station";
export { Medal, medalTiers, type MedalTier } from "./medal";
export { FillBox, Meter, Ring } from "./meter";
export { Facts, Grid, Panel, type Fact } from "./panel";
export { useScrollingRow } from "./row";
export { Segments, type Segment } from "./segments";
export { Slot, Slots } from "./slot";
export { Stat, StatStrip } from "./stat";
export { StationArt } from "./station-art";
export { Empty, ErrorNotice, Loading, Notice } from "./states";
export { Table, type Column } from "./table";
export { Tabs, useTab, type Tab } from "./tabs";
export { Tile } from "./tile";
export { exactTime, relativeTime, useNow, type Time } from "./time";
// Charts are in "./chart", because their library is large and only some pages have any.
