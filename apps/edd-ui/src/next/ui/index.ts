/** The dashboard's components. Every page is built from these; see "Components" in the README. */
export { Ago } from "./ago";
export { Star, StarField, starClass, starColors, type StarClass } from "./art";
export { Badge, type Tone } from "./badge";
export { Banner } from "./banner";
export { Button, ButtonLink } from "./button";
export { Choice } from "./choice";
export { classes } from "./classes";
export { Choices, useChoice, type Option } from "./choices";
export { CopyButton, SystemName } from "./copy";
export { Chip, ChipLink, Chips, Field, Has } from "./field";
export { Hero } from "./hero";
export { Icon, type IconName } from "./icon";
export { MaterialGrade, MaterialKind, Rank, careers, materialGrades, materialKinds, type Career, type Grade, type Kind } from "./icons/game";
export { StationIcon } from "./icons/station";
export { Medal, medalTiers, type MedalTier } from "./medal";
export { Menu, MenuFold, MenuItem, MenuLink } from "./menu";
export { FillBox, Meter, Ring, Scale } from "./meter";
export { Facts, Grid, Panel, type Fact } from "./panel";
export { ShipArt } from "./ship-art";
export { useScrollingRow } from "./row";
export { Segments, type Segment } from "./segments";
export { Slot, Slots } from "./slot";
export { Stat, StatStrip } from "./stat";
export { StationArt } from "./station-art";
export { Empty, ErrorNotice, Loading, Notice } from "./states";
export { Table, type Column } from "./table";
export { Tabs, useTab, type Tab } from "./tabs";
export { Tile } from "./tile";
export { Verdict } from "./verdict";
export { exactTime, relativeTime, useNow, type Time } from "./time";
// Charts are in "./chart", because their library is large and only some pages have any. Planets and `SystemArt` are in
// "./system-art", because their looks would be in what every page loads first.
