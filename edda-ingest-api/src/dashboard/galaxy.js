"use strict";

const GalaxyDashboard = (() => {
	const unknown = "Unknown";
	const statusText = {
		not_configured: "Not configured",
		unavailable: "Unavailable",
		busy: "Sampling in progress",
		missing: "Missing",
		migration_required: "Not available: apply the galaxy-sync migration.",
	};

	function node(tag, text) {
		const element = document.createElement(tag);
		if (text != null) element.textContent = text;
		return element;
	}

	function count(value) {
		return value == null ? unknown : BigInt(value).toLocaleString();
	}

	function date(value) {
		if (value == null) return unknown;
		const time = new Date(typeof value === "number" ? value * 1000 : value);
		return Number.isNaN(time.getTime()) ? unknown : time.toLocaleString();
	}

	function table(headers, rows) {
		const wrap = node("div");
		wrap.className = "storage-table-wrap";
		wrap.tabIndex = 0;
		const grid = node("table");
		const headings = grid.createTHead().insertRow();
		for (const name of headers) {
			const heading = node("th", name);
			heading.scope = "col";
			headings.append(heading);
		}
		const body = grid.createTBody();
		for (const values of rows) {
			const row = body.insertRow();
			for (const value of values) {
				const cell = node("td");
				cell.append(value);
				row.append(cell);
			}
		}
		wrap.append(grid);
		return wrap;
	}

	function duration(seconds) {
		if (!Number.isFinite(seconds)) return unknown;
		const units = [[86400, "d"], [3600, "h"], [60, "m"], [1, "s"]];
		const parts = units.map(([divisor, unit]) => {
			const whole = Math.floor(seconds / divisor);
			seconds %= divisor;
			return whole ? `${whole}${unit}` : "";
		}).filter(Boolean);
		return parts.slice(0, 2).join(" ") || "0s";
	}

	function age(value, now) {
		const label = node("time", unknown);
		if (value != null) {
			const timestamp = typeof value === "number" ? value * 1000 : Date.parse(value);
			if (Number.isFinite(timestamp)) {
				label.dateTime = new Date(timestamp).toISOString();
				label.dataset.observed = timestamp;
				label.title = date(value);
				updateAge(label, now);
			}
		}
		return label;
	}

	function updateAge(label, now) {
		const seconds = (now - Number(label.dataset.observed)) / 1000;
		label.textContent = seconds < -1 ? `in ${duration(-seconds)}` : `${duration(Math.max(0, seconds))} ago`;
	}

	function observed(label, value, now) {
		const note = node("p", `${label} · `);
		note.append(age(value, now));
		return note;
	}

	function bytes(value) {
		if (value == null) return unknown;
		const exact = BigInt(value);
		const units = ["B", "KiB", "MiB", "GiB", "TiB", "PiB"];
		let power = 1n;
		let unit = 0;
		while (unit < units.length - 1 && exact >= power * 1024n) {
			power *= 1024n;
			unit++;
		}
		if (!unit) return `${count(exact)} B`;
		const tenths = (exact * 10n + power / 2n) / power;
		const decimal = tenths % 10n;
		const separator = new Intl.NumberFormat().formatToParts(1.1).find(part => part.type === "decimal").value;
		return `${count(tenths / 10n)}${decimal ? separator + decimal : ""} ${units[unit]}`;
	}

	function metrics(entries) {
		const list = node("dl");
		list.className = "galaxy-metrics";
		for (const [name, value] of entries) {
			const metric = node("div");
			metric.append(node("dt", name), node("dd", value));
			list.append(metric);
		}
		return list;
	}

	function grid(...children) {
		const block = node("div");
		block.className = "galaxy-grid";
		block.append(...children);
		return block;
	}

	function svg(tag, attrs = {}) {
		const element = document.createElementNS("http://www.w3.org/2000/svg", tag);
		for (const [key, value] of Object.entries(attrs)) element.setAttribute(key, value);
		return element;
	}

	function chart(title, points, options) {
		const figure = node("figure");
		figure.append(node("figcaption", title));
		const visible = points.filter(([, value]) => value != null);
		if (!visible.length) {
			figure.append(node("p", "No samples."));
			return figure;
		}
		const width = 360, height = 110, pad = 4;
		const minX = visible[0][0], maxX = visible.at(-1)[0];
		const maxY = visible.reduce((max, [, all, populated]) =>
			Math.max(max, Number(all), Number(populated ?? 0)), 1);
		const x = value => minX === maxX ? width / 2 : pad + (width - 2 * pad) * (value - minX) / (maxX - minX);
		const y = value => height - pad - (height - 2 * pad) * Number(value) / maxY;
		const graph = svg("svg", { viewBox: `0 0 ${width} ${height}`, role: "img", "aria-label": title });
		graph.classList.add("galaxy-chart");
		graph.append(svg("path", { d: `M0 ${height - pad} H${width}`, class: "galaxy-axis" }));
		if (options.bars) {
			const barWidth = Math.min(28, (width - 2 * pad) / (maxX - minX + 1));
			for (const [at, value, populated] of visible) {
				const bar = (amount, kind) => svg("rect", {
					x: Math.max(0, x(at) - barWidth / 2), y: y(amount), width: barWidth,
					height: height - pad - y(amount), class: kind,
				});
				const all = bar(value, "galaxy-bar");
				const hint = svg("title");
				hint.textContent = `${options.x(at)} · ${options.y(value)}${populated == null ? "" : ` · ${count(populated)} populated`}`;
				all.append(hint);
				graph.append(all);
				if (populated != null) graph.append(bar(populated, "galaxy-populated-bar"));
			}
		} else {
			let path = "";
			let previous = false;
			for (const [at, value] of points) {
				if (value == null) {
					previous = false;
					continue;
				}
				path += `${previous ? "L" : "M"}${x(at)} ${y(value)} `;
				previous = true;
			}
			graph.append(svg("path", { d: path, class: "galaxy-line" }));
			const [at, value] = visible.at(-1);
			graph.append(svg("circle", { cx: x(at), cy: y(value), r: 3, class: "galaxy-bar" }));
		}
		figure.append(graph, node("p", `${options.x(minX)} to ${options.x(maxX)} · ${options.describe(visible)}`));
		return figure;
	}

	function renderLocal(local, now) {
		const section = node("section");
		section.append(node("h3", "Local checkpoint files"));
		section.append(node("p", "Checkpoints report the scanned ordinal without a source total or ETA."));
		if (local.status !== "available") section.append(node("p", statusText[local.status]));
		if (local.truncated) section.append(node("p", "Checkpoint listing limit reached."));
		if (local.imports?.length) {
			section.append(table(
				["Checkpoint", "Status", "Ordinal", "Selected", "Outside", "Deferred", "Skipped future patches", "Records/s", "Observed"],
				local.imports.map(item => [
					item.name, item.restarted ? "Restarted" : item.complete ? "Complete" : statusText[item.status] ?? "Incomplete",
					count(item.ordinal), count(item.selected), count(item.outside), count(item.deferred),
					count(item.skipped_future_patches), number(item.items_per_second), age(item.modified_at_unix, now),
				]),
			));
		}
		return section;
	}

	function number(value) {
		return value == null ? unknown : Number(value).toLocaleString(undefined, { maximumFractionDigits: 2 });
	}

	function renderImport(item, now) {
		const section = node("section");
		section.className = "galaxy-card";
		const latest = item.latest;
		const position = latest.source_position == null ? null : BigInt(latest.source_position);
		const total = latest.source_total == null ? null : BigInt(latest.source_total);
		section.append(
			node("h3", item.source),
			observed(`${item.root} · scope ${item.scope_hash} · ${latest.complete ? "Complete" : "Incomplete"} · Observed`, latest.observed_at, now),
		);
		if (position != null && total > 0n && position >= 0n && position <= total) {
			const percent = Number(position * 10000n / total) / 100;
			const progress = node("progress");
			progress.max = 100;
			progress.value = percent;
			progress.setAttribute("aria-label", "Source progress");
			section.append(progress, node("p", `${percent.toFixed(2)}% · ${count(position)} of ${count(total)} source units`));
		} else {
			section.append(node("p", "Percentage unavailable. This import has no usable source position and total."));
		}
		const entries = [
			["Ordinal", count(latest.ordinal)], ["Selected", count(latest.selected)], ["Outside", count(latest.outside)],
			["Deferred", count(latest.deferred)], ["Skipped future patches", count(latest.skipped_future_patches)],
			["Records/s", latest.complete ? "Complete" : number(latest.items_per_second)],
			["ETA at sample", latest.complete ? "Complete" : latest.eta_seconds == null ? unknown : duration(Number(latest.eta_seconds))],
		];
		section.append(metrics(entries));
		const draw = (title, index, format) => chart(title, item.history.map(row => [Date.parse(row[0]), row[index]]), {
			x: time => date(time / 1000), describe: points => `Latest chart value ${format(points.at(-1)[1])}`,
		});
		section.append(grid(
			draw("Selected systems stored", 1, count),
			draw("Records scanned", 2, count),
			draw("Database size", 3, bytes),
		));
		return section;
	}

	function disk(data, now) {
		const section = node("section");
		const recent = data.imports?.[0]?.latest;
		const free = recent?.database_volume_free_bytes;
		const total = recent?.database_volume_total_bytes;
		const used = free != null && total != null && BigInt(total) >= BigInt(free)
			? BigInt(total) - BigInt(free) : null;
		section.append(node("h3", "Database disk"), metrics([
			["Volume free", bytes(free)], ["Volume used", bytes(used)], ["Volume total", bytes(total)],
			["Database at import sample", bytes(recent?.database_bytes)], ["Database size · live", bytes(data.database_bytes)],
		]));
		if (recent) section.append(observed(`Volume sample from ${data.imports[0].source}`, recent.observed_at, now));
		section.append(observed("Live database size measured", data.sampled_at_unix, now));
		return section;
	}

	function renderImports(data, now = Date.now()) {
		const fragment = document.createDocumentFragment();
		fragment.append(node("h2", "Import progress"));
		if (data.status !== "available") {
			const status = node("p", statusText[data.status]);
			status.setAttribute("role", "status");
			fragment.append(status);
		} else if (!data.imports.length) {
			fragment.append(node("p", "No database progress samples in the last seven days."));
		}
		if (data.database_bytes != null || data.imports?.length) fragment.append(disk(data, now));
		for (const item of data.imports ?? []) fragment.append(renderImport(item, now));
		if (data.local) fragment.append(renderLocal(data.local, now));
		return fragment;
	}

	function select(label, values, value, update, key) {
		const control = node("label", label);
		const input = node("select");
		input.dataset.galaxyControl = key;
		for (const [id, text] of values) {
			const option = node("option", text);
			option.value = id;
			input.append(option);
		}
		input.value = value;
		input.addEventListener("change", () => update(input.value));
		control.append(input);
		return control;
	}

	function heatmap(data, view) {
		const section = node("section");
		section.append(node("h3", "System density · X/Z"));
		if (!data.galaxy_grid && !data.detail_grid) {
			section.append(node("p", "No density grid."));
			return section;
		}
		const body = node("div");
		const controls = node("div");
		controls.className = "galaxy-controls";
		const options = [];
		if (data.detail_grid) options.push(["detail", "Detail grid"]);
		if (data.galaxy_grid) options.push(["galaxy", "Galaxy-wide grid"]);
		let layout = options.some(([kind]) => kind === view.grid) ? view.grid : options[0][0];
		let filter = view.filter === "populated" ? "populated" : "all";
		const draw = () => {
			body.replaceChildren(density(data[`${layout}_grid`], data.landmarks ?? [], filter === "populated"));
		};
		controls.append(
			select("Systems", [["all", "All"], ["populated", "Populated"]], filter,
				value => { filter = value; draw(); }, "filter"),
			select("Grid", options, layout, value => { layout = value; draw(); }, "grid"),
		);
		draw();
		section.append(controls, body);
		return section;
	}

	function density(map, landmarks, populated) {
		const figure = node("figure");
		const size = 560, margin = 20;
		const scale = (size - 2 * margin) / Math.max(map.width, map.height);
		const width = map.width * scale, height = map.height * scale;
		const canvas = node("canvas");
		canvas.width = Math.ceil(width + 2 * margin);
		canvas.height = Math.ceil(height + 2 * margin);
		canvas.setAttribute("role", "img");
		canvas.setAttribute("aria-label", `${populated ? "Populated" : "All"} systems per cell. X to the right, Z up.`);
		const ctx = canvas.getContext("2d");
		const index = populated ? 3 : 2;
		let total = 0n;
		let peak = 0n;
		for (const cell of map.cells) {
			const value = BigInt(cell[index]);
			total += value;
			if (value > peak) peak = value;
		}
		if (ctx) {
			for (const cell of map.cells) {
				const value = Number(cell[index]);
				if (!value) continue;
				const opacity = 0.15 + 0.85 * Math.log1p(value) / Math.log1p(Number(peak));
				ctx.fillStyle = `rgba(112, 233, 205, ${opacity})`;
				ctx.fillRect(Math.floor(margin + cell[0] * scale), Math.floor(margin + (map.height - 1 - cell[1]) * scale),
					Math.ceil(scale), Math.ceil(scale));
			}
			ctx.strokeStyle = "#526273";
			ctx.strokeRect(margin, margin, width, height);
		}
		const names = [];
		if (ctx) {
			ctx.font = "18px system-ui";
			ctx.lineWidth = 3;
			for (const mark of landmarks) {
				const x = (mark.x - map.origin_x) / map.cell_ly;
				const z = (mark.z - map.origin_z) / map.cell_ly;
				if (x < 0 || x >= map.width || z < 0 || z >= map.height) continue;
				names.push(mark.name);
				const px = margin + x * scale, py = margin + (map.height - z) * scale;
				ctx.fillStyle = "#ffe2a3";
				ctx.fillRect(px - 2, py - 2, 5, 5);
				const labelX = Math.max(2, Math.min(px + 6, canvas.width - ctx.measureText(mark.name).width - 4));
				ctx.strokeStyle = "#0d1116";
				ctx.strokeText(mark.name, labelX, py - 5);
				ctx.fillText(mark.name, labelX, py - 5);
			}
		}
		figure.append(canvas, node("p",
			`${count(total)} mapped systems · peak ${count(peak)} per ${number(map.cell_ly)} ly cell · X right, Z up · brighter cells contain more systems.`));
		if (names.length) figure.append(node("p", `Landmarks · ${names.join(", ")}`));
		return figure;
	}

	function categories(title, entries, field, other, people = false) {
		const section = node("section");
		section.append(node("h3", title));
		const rows = [...(entries ?? [])];
		if (other != null && BigInt(other) > 0n) rows.push({label: "Other categories", [field]: other});
		if (!rows.length) {
			section.append(node("p", "No reported categories."));
			return section;
		}
		const max = rows.reduce((largest, row) => {
			const amount = BigInt(row[field]);
			return amount > largest ? amount : largest;
		}, 1n);
		const list = node("ul");
		list.className = "galaxy-bars";
		for (const row of rows) {
			const line = node("li");
			const bar = node("meter");
			bar.max = 100;
			bar.value = Math.max(BigInt(row[field]) > 0n ? 0.2 : 0, Number(BigInt(row[field]) * 10000n / max) / 100);
			bar.setAttribute("aria-hidden", "true");
			const caption = node("span", `${count(row[field])}${people && row.population != null ? ` · ${count(row.population)} people` : ""}`);
			line.append(node("strong", row.label), caption, bar);
			list.append(line);
		}
		section.append(list);
		return section;
	}

	function snapshotNote(kind, snapshot, now) {
		const name = kind === "import" ? "Import snapshot" : "Store snapshot";
		const parts = [name, snapshot.source, snapshot.complete ? "Complete" : "Incomplete"];
		if (snapshot.ordinal != null) parts.push(`Ordinal ${count(snapshot.ordinal)}`);
		return observed(parts.filter(Boolean).join(" · "), snapshot.observed_at, now);
	}

	function renderAtlas(snapshot, kind, view, now) {
		const section = node("section");
		const data = snapshot.data;
		section.append(snapshotNote(kind, snapshot, now));
		if (data?.schema !== 1) {
			section.append(node("p", "Unsupported coverage snapshot schema."));
			return section;
		}
		if (BigInt(snapshot.resumed_gap_ordinals ?? data.resumed_gap_ordinals ?? 0) > 0n) {
			section.append(node("p", `Resumed import · ${count(snapshot.resumed_gap_ordinals ?? data.resumed_gap_ordinals)} earlier ordinals omitted from this snapshot.`));
		}
		if (data.truncated) section.append(node("p", "Snapshot contains truncated results."));
		section.append(metrics([
			["Systems", count(data.systems)], ["Populated systems", count(data.populated)],
			["Population unknown", count(data.population_unknown)], ["People", count(data.people)],
		]));
		if (data.bounds) {
			const [x, y, z] = data.bounds.min;
			const [maxX, maxY, maxZ] = data.bounds.max;
			section.append(node("p", `X ${number(x)} to ${number(maxX)} ly · Y ${number(y)} to ${number(maxY)} ly · Z ${number(z)} to ${number(maxZ)} ly`));
		}
		const height = data.height;
		const histogram = height ? chart("Height distribution · Y", height.bins, {
			bars: true, x: index => `${number(height.origin_y + index * height.bin_ly)} ly`, y: count,
			describe: () => `${number(height.bin_ly)} ly per bin · Blue shows populated systems`,
		}) : node("p", "No height distribution.");
		section.append(grid(heatmap(data, view), histogram), grid(
			categories("System allegiance", data.allegiance, "systems", data.other?.allegiance, true),
			categories("Primary system economy", data.economy, "systems", data.other?.economy),
			categories("Station types", data.stations, "count", data.other?.stations),
			categories("Population buckets", data.population_buckets, "systems"),
		));
		return section;
	}

	function evidence(snapshot, now) {
		const section = node("section");
		section.className = "galaxy-card";
		section.append(node("h3", "Evidence sources"));
		if (!snapshot || snapshot.data?.schema !== 1 || !snapshot.data.evidence) {
			section.append(node("p", "Evidence unavailable. Run coverage-snapshot on the target database."));
			return section;
		}
		section.append(snapshotNote("store", snapshot, now));
		const evidence = snapshot.data.evidence;
		if (evidence.sources.length) section.append(table(
			["Source", "Observations", "Future dated", "First seen", "Last seen"],
			evidence.sources.map(row => [row.label, count(row.observations), count(row.future_dated), date(row.first_seen), date(row.last_seen)]),
		));
		else section.append(node("p", "No evidence sources reported."));
		section.append(chart("EDDN observations by day · UTC",
			evidence.eddn_days.map(([day, total]) => [Date.parse(day) / 86400000, total]), {
				bars: true, x: day => new Date(day * 86400000).toISOString().slice(0, 10), y: count,
				describe: points => `${count(points.reduce((sum, [, value]) => sum + BigInt(value), 0n))} observations in shown days`,
			},
		));
		return section;
	}

	function renderCoverage(data, view = {}, now = Date.now()) {
		const fragment = document.createDocumentFragment();
		fragment.append(node("h2", "Galaxy coverage"));
		if (data.status !== "available") {
			const status = node("p", statusText[data.status]);
			status.setAttribute("role", "status");
			fragment.append(status);
			return fragment;
		}
		const snapshots = data.snapshots;
		const options = [["import", "Import snapshot"], ["store", "Store snapshot"]].filter(([kind]) => snapshots[kind]);
		if (!options.length) fragment.append(node("p", "No coverage snapshots have been published."));
		else {
			const body = node("div");
			const controls = node("div");
			controls.className = "galaxy-controls";
			const initial = snapshots[view.snapshot] ? view.snapshot : options[0][0];
			const draw = kind => {
				const choices = Object.fromEntries([...body.querySelectorAll("[data-galaxy-control]")]
					.map(control => [control.dataset.galaxyControl, control.value]));
				body.replaceChildren(renderAtlas(snapshots[kind], kind, {...view, ...choices}, now));
			};
			controls.append(select("Coverage source", options, initial, draw, "snapshot"));
			draw(initial);
			fragment.append(controls, body);
		}
		fragment.append(evidence(snapshots.store, now));
		return fragment;
	}

	function renderWriteTiming(data, view = {}, now = Date.now()) {
		const fragment = document.createDocumentFragment();
		fragment.append(node("h2", "Store write timing"));
		if (data.status !== "available") {
			const status = node("p", statusText[data.status] ?? unknown);
			status.setAttribute("role", "status");
			fragment.append(status);
			return fragment;
		}
		const timing = value => {
			if (value == null) return unknown;
			if (value < 1000) return `${number(value)} µs`;
			return `${number(value / 1000)} ms`;
		};
		for (const [kind, title] of [["eddn", "EDDN"], ["import", "Import"]]) {
			const section = node("section");
			section.className = "galaxy-card";
			section.append(node("h3", title));
			const phases = data.phases.filter(item => item.source_kind === kind);
			if (!phases.length) {
				section.append(node("p", "No timing windows have been published."));
				fragment.append(section);
				continue;
			}
			section.append(table(
				["Phase", "Operations/s", "Rows/s", "p50", "p95", "Max", "Errors", "Window age"],
				phases.map(({ phase, latest }) => [
					phase, number(latest?.operations_per_second), number(latest?.rows_per_second),
					timing(latest?.p50_micros), timing(latest?.p95_micros), timing(latest?.max_micros),
					count(latest?.errors), age(latest?.window_end, now),
				]),
			));
			const trends = node("div");
			const draw = phase => {
				const item = phases.find(item => item.phase === phase);
				const drawMetric = (label, field, format) => {
					const points = [];
					for (const sample of item.trend) {
						const previous = points.at(-1);
						if (previous && sample.window_end - previous[0] > 300) {
							points.push([previous[0] + 300, null]);
						}
						points.push([sample.window_end, sample[field]]);
					}
					return chart(label, points, {
						x: date,
						describe: visible => `Latest chart value ${format(visible.at(-1)[1])}`,
					});
				};
				trends.replaceChildren(grid(
					drawMetric("p50", "p50_micros", timing),
					drawMetric("p95", "p95_micros", timing),
					drawMetric("Max", "max_micros", timing),
					drawMetric("Rows/s", "rows_per_second", number),
				));
			};
			const key = `write-timing-${kind}`;
			const initial = phases.find(item => item.phase === view[key])?.phase ?? phases[0].phase;
			const controls = node("div");
			controls.className = "galaxy-controls";
			controls.append(select("24-hour trend", phases.map(item => [item.phase, item.phase]), initial, draw, key));
			draw(initial);
			section.append(controls, trends);
			fragment.append(section);
		}
		return fragment;
	}

	const busy = new WeakSet();
	const lastPayload = new WeakMap();

	function renderInto(target, part, data, now) {
		const controls = [...target.querySelectorAll("[data-galaxy-control]")];
		const view = Object.fromEntries(controls.map(control => [control.dataset.galaxyControl, control.value]));
		const tables = [...target.querySelectorAll(".storage-table-wrap")];
		const focused = document.activeElement;
		const offsets = tables.map(table => table.scrollLeft);
		const renderers = {
			imports: () => renderImports(data, now),
			coverage: () => renderCoverage(data, view, now),
			"write-timing": () => renderWriteTiming(data, view, now),
		};
		target.replaceChildren(renderers[part]());
		target.querySelectorAll(".storage-table-wrap").forEach((table, index) => {
			if (tables[index] === focused) table.focus({preventScroll:true});
			table.scrollLeft = offsets[index] ?? 0;
		});
		if (controls.includes(focused)) {
			target.querySelector(`[data-galaxy-control="${focused.dataset.galaxyControl}"]`)?.focus({preventScroll:true});
		}
	}

	async function refresh(session, request, parse) {
		if (!session || session.controller.signal.aborted || busy.has(session)) return;
		busy.add(session);
		try {
			await Promise.all(["imports", "coverage", "write-timing"].map(async part => {
				const target = document.getElementById(`galaxy-${part}`);
				let payload;
				let data;
				try {
					const response = await request(`/v1/dashboard/galaxy/${part}`, session);
					payload = await response.text();
					data = parse(payload);
				} catch {
					payload = '{"status":"unavailable"}';
					data = { status: "unavailable" };
				}
				if (session.controller.signal.aborted) return;
				const now = Date.now();
				if (payload !== lastPayload.get(target) && !(data.status === "busy" && lastPayload.has(target))) {
					renderInto(target, part, data, now);
					lastPayload.set(target, payload);
				} else {
					target.querySelectorAll("[data-observed]").forEach(label => updateAge(label, now));
				}
			}));
		} finally {
			busy.delete(session);
		}
	}

	async function poll(session, request, parse, sleep) {
		while (!session.controller.signal.aborted) {
			if (!document.getElementById("galaxy-view").hidden) await refresh(session, request, parse);
			await sleep(5000, session.controller.signal);
		}
	}

	return { renderImports, renderCoverage, renderWriteTiming, refresh, poll };
})();
