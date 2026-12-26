import { createSortedRowModel, rowSortingFeature, tableFeatures, useTable, type ColumnDef, type RowData } from "@tanstack/react-table";
import { useMemo, useState, type ReactNode } from "react";
import { Button } from "./button";
import { classes, isUnknown } from "./classes";
import { Icon } from "./icon";
import { Empty } from "./states";
import styles from "./table.module.css";

const features = tableFeatures({ rowSortingFeature, sortedRowModel: createSortedRowModel(), sortFns: {} });
const collator = new Intl.Collator("en", { numeric: true, sensitivity: "base" });
const compare = (a: unknown, b: unknown) => typeof a === "number" && typeof b === "number" ? a - b : collator.compare(String(a), String(b));

export interface Column<Row> {
	/** Unique within the table. */
	id: string;
	label: string;
	/** What to sort by. Without it, nobody can sort by the column. Missing values come last either way. */
	value?: (row: Row) => string | number | null | undefined;
	/** What to show, if it is not the value itself. */
	cell?: (row: Row) => ReactNode;
	/** For numbers. */
	end?: boolean;
	/** For sentences. */
	wrap?: boolean;
	/** For the first column: a short name for the row, if the cell holds more than that. Screen readers repeat it at each cell. */
	name?: (row: Row) => string;
	/** The first sort goes from high to low. */
	descending?: boolean;
}

/**
 * Rows to read and to sort. The first column names the row. Keep `columns` outside the
 * component or memoize them. On a phone, `narrow="cards"` stacks the cells of each row.
 */
export function Table<Row extends RowData>({ label, columns, rows, rowKey, sort, narrow = "cards", limit = 100, empty }: {
	label: string; columns: readonly Column<Row>[]; rows: readonly Row[]; rowKey: (row: Row) => string;
	/** The first sort: a column's ID, and `true` for high to low. Without it, rows keep their order. */
	sort?: [id: string, descending?: boolean]; narrow?: "cards" | "scroll";
	/** Rows to show before someone asks for more. */
	limit?: number; empty?: ReactNode;
}) {
	const [shown, setShown] = useState(limit);
	const definitions = useMemo(() => columns.map(({ id, value, descending }): ColumnDef<typeof features, Row> => ({
		id, accessorFn: row => { const known = value?.(row); return isUnknown(known) ? undefined : known; }, enableSorting: value !== undefined, sortDescFirst: descending ?? false,
		sortFn: (a, b, id) => compare(a.getValue(id), b.getValue(id)), sortUndefined: "last",
	})), [columns]);
	const table = useTable({
		features, columns: definitions, data: rows as Row[], getRowId: rowKey, enableSortingRemoval: false,
		initialState: { sorting: sort ? [{ id: sort[0], desc: sort[1] ?? false }] : [] },
	});
	if (!rows.length) return empty ?? <Empty title="Nothing here yet" />;
	const [headers] = table.getHeaderGroups();
	const sorted = table.getRowModel().rows;
	const sorting = table.state.sorting[0] as { id: string; desc: boolean } | undefined;
	return <>
		{/* Cards have no header, so this sorts them. */}
		{narrow === "cards" && rows.length > 1 && columns.some(({ value }) => value) && <div className={styles.order}>
			<label>Sort by <select value={sorting?.id ?? ""} onChange={({ target }) =>
				table.setSorting([{ id: target.value, desc: columns.find(({ id }) => id === target.value)?.descending ?? false }])}>
				{!sorting && <option value="" disabled>Choose…</option>}
				{columns.filter(({ value }) => value).map(({ id, label }) => <option key={id} value={id}>{label}</option>)}
			</select></label>
			{sorting && <Button onClick={() => table.setSorting([{ ...sorting, desc: !sorting.desc }])}>{sorting.desc ? "Descending" : "Ascending"}</Button>}
		</div>}
		<div className={classes(styles.frame, narrow === "cards" && styles.cards)}>
			<table className={styles.table} aria-label={label}>
				<thead><tr>{headers.headers.map(({ column }, index) => {
					const { label, end } = columns[index];
					const direction = column.getIsSorted();
					return <th key={column.id} scope="col" className={end ? styles.end : undefined}
						aria-sort={direction ? direction === "asc" ? "ascending" : "descending" : undefined}>
						{column.getCanSort() ? <button type="button" className={styles.sort} onClick={column.getToggleSortingHandler()}>
							{label}<Icon name={direction ? "chevron-up" : "sort"} size="1em" /></button> : label}
					</th>;
				})}</tr></thead>
				<tbody>{sorted.slice(0, shown).map(row => <tr key={row.id}>{columns.map((column, index) => {
					const content = column.cell ? column.cell(row.original) : column.value?.(row.original);
					const Cell = index ? "td" : "th";
					return <Cell key={column.id} scope={index ? undefined : "row"} aria-label={index ? undefined : column.name?.(row.original)} data-label={column.label}
						className={classes(column.end && styles.end, column.wrap && styles.wrap)}>
						{isUnknown(content) ? <span className={styles.unknown}>Unknown</span> : content}</Cell>;
				})}</tr>)}</tbody>
			</table>
		</div>
		{sorted.length > shown && <div className={styles.more}>
			<Button onClick={() => setShown(shown + limit)}>Show {Math.min(limit, sorted.length - shown)} more of {sorted.length}</Button></div>}
	</>;
}
