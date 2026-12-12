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

	function table(headers, rows, keys = [], label = `${headers.slice(0, 3).join(", ")} table`) {
		const wrap = node("div");
		wrap.className = "storage-table-wrap";
		wrap.tabIndex = 0;
		wrap.setAttribute("role", "region");
		wrap.setAttribute("aria-label", label);
		const grid = node("table");
		const headings = grid.createTHead().insertRow();
		for (const name of headers) {
			const heading = node("th", name);
			heading.scope = "col";
			headings.append(heading);
		}
		const body = grid.createTBody();
		for (const [index, values] of rows.entries()) {
			const row = body.insertRow();
			if (keys[index] != null) row.dataset.key = keys[index];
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
		const value = seconds < -1 ? `in ${duration(-seconds)}` : `${duration(Math.max(0, seconds))} ago`;
		if (label.textContent !== value) label.firstChild.data = value;
	}

	function observed(label, value, now) {
		const note = node("p", `${label} · `);
		note.className = "galaxy-sample";
		note.title = `${label} · ${date(value)}`;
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
		const width = 360, height = 110, pad = 4;
		const minX = visible[0]?.[0] ?? 0, maxX = visible.at(-1)?.[0] ?? 0;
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
			const last = visible.at(-1);
			graph.append(svg("circle", { cx: x(last?.[0] ?? 0), cy: y(last?.[1] ?? 0), r: last ? 3 : 0, class: "galaxy-bar" }));
		}
		const caption = node("p", visible.length ? `${options.x(minX)} to ${options.x(maxX)} · ${options.describe(visible)}` : "No samples.");
		caption.className = "galaxy-chart-caption";
		figure.append(graph, caption);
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
				local.imports.map(item => item.name),
			));
		}
		section.dataset.key = "local";
		return section;
	}

	function number(value) {
		return value == null ? unknown : Number(value).toLocaleString(undefined, { maximumFractionDigits: 2 });
	}

	function importKey(item) {
		return JSON.stringify([item.source, item.root, item.scope_hash]);
	}

	function renderImport(item, now) {
		const section = node("section");
		section.className = "galaxy-card";
		section.dataset.key = importKey(item);
		const latest = item.latest;
		const position = latest.source_position == null ? null : BigInt(latest.source_position);
		const total = latest.source_total == null ? null : BigInt(latest.source_total);
		section.append(
			node("h3", item.source),
			observed(`${item.root} · scope ${item.scope_hash} · ${latest.complete ? "Complete" : "Incomplete"} · Observed`, latest.observed_at, now),
		);
		const usable = position != null && total > 0n && position >= 0n && position <= total;
		const percent = usable ? Number(position * 10000n / total) / 100 : 0;
		const progress = node("progress");
		progress.max = 100;
		progress.value = percent;
		progress.setAttribute("aria-label", "Source progress");
		progress.classList.toggle("progress-unavailable", !usable);
		progress.setAttribute("aria-hidden", String(!usable));
		section.append(progress, node("p", usable ? `${percent.toFixed(2)}% · ${count(position)} of ${count(total)} source units` : "Percentage unavailable."));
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
		section.dataset.key = "disk";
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
		// The feed orders imports by the latest observation. Keep cards in
		// identity order so a new sample cannot move the user's scroll anchor.
		const imports = [...(data.imports ?? [])].sort((a, b) => importKey(a).localeCompare(importKey(b)));
		for (const item of imports) fragment.append(renderImport(item, now));
		if (data.local) fragment.append(renderLocal(data.local, now));
		return fragment;
	}

	function select(label, values, value, key) {
		const control = node("label", label);
		const input = node("select");
		input.dataset.galaxyControl = key;
		for (const [id, text] of values) {
			const option = node("option", text);
			option.value = id;
			input.append(option);
		}
		input.value = value;
		input.dataset.initial = value;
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
		const controls = node("div");
		controls.className = "galaxy-controls";
		const options = [];
		if (data.detail_grid) options.push(["detail", "Detail grid"]);
		if (data.galaxy_grid) options.push(["galaxy", "Galaxy-wide grid"]);
		const layout = options.some(([kind]) => kind === view.grid) ? view.grid : options[0][0];
		const filter = view.filter === "populated" ? "populated" : "all";
		controls.append(
			select("Systems", [["all", "All"], ["populated", "Populated"]], filter, "filter"),
			select("Grid", options, layout, "grid"),
		);
		section.append(controls, density(data[`${layout}_grid`], data.landmarks ?? [], filter === "populated"));
		return section;
	}

	const canvasContents = new WeakMap();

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
		canvasContents.set(canvas, JSON.stringify([map, landmarks, populated]));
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
		for (const {scope_hash, chain} of data.spansh_coverage ?? []) {
			const section = node("section");
			section.append(node("h3", "Spansh coverage"), node("p", `Scope ${scope_hash}`));
			const anchor = chain.anchor;
			section.append(
				node("p", `Baseline: ${chain.baseline_status}`),
				node("p", `Anchor: ${anchor ? `${anchor.cutoff} (${anchor.etag})` : unknown}`),
				node("p", `Continuous since: ${chain.continuous_since ?? unknown}`),
				node("p", `Covered until: ${chain.covered_until ?? unknown}`),
			);
			if (chain.incomplete_baseline) {
				section.append(node("p", `Incomplete full baseline: ${chain.incomplete_baseline.cutoff}`));
			}
			if (chain.legacy_watermark) {
				section.append(node("p", `Legacy watermark (unanchored): ${chain.legacy_watermark}`));
			}
			for (const {from, until} of chain.gaps) {
				section.append(node("p", `Gap: ${from} to ${until}`));
			}
			fragment.append(section);
		}
		const snapshots = data.snapshots;
		const options = [["import", "Import snapshot"], ["store", "Store snapshot"]].filter(([kind]) => snapshots[kind]);
		if (!options.length) fragment.append(node("p", "No coverage snapshots have been published."));
		else {
			const controls = node("div");
			controls.className = "galaxy-controls";
			const kind = snapshots[view.snapshot] ? view.snapshot : options[0][0];
			controls.append(select("Coverage source", options, kind, "snapshot"));
			fragment.append(controls, renderAtlas(snapshots[kind], kind, view, now));
		}
		fragment.append(evidence(snapshots.store, now));
		return fragment;
	}

	const latencySeries = [
		["p50", "p50_micros"], ["p90", "p90_micros"], ["p99", "p99_micros"], ["Max", "max_micros"],
	];

	function timing(value) {
		if (value == null) return unknown;
		if (value < 1000) return `${number(value)} µs`;
		return value < 1000000 ? `${number(value / 1000)} ms` : `${number(value / 1000000)} s`;
	}

	const latencyPlots = new WeakMap();
	const latencyPointers = new WeakMap();

	function showLatencySample(graph, pointer) {
		const plot = latencyPlots.get(graph);
		if (!plot.points.length) return;
		const position = graph.createSVGPoint();
		position.x = pointer.clientX;
		position.y = pointer.clientY;
		const transform = graph.getScreenCTM();
		if (!transform) return;
		const cursor = position.matrixTransform(transform.inverse()).x;
		const sample = plot.points.reduce((nearest, point) =>
			Math.abs(plot.x(point.window_end) - cursor) < Math.abs(plot.x(nearest.window_end) - cursor) ? point : nearest);
		const line = graph.querySelector(".latency-cursor");
		const x = plot.x(sample.window_end);
		line.setAttribute("x1", x);
		line.setAttribute("x2", x);
		line.removeAttribute("visibility");
		graph.parentElement.querySelector(".latency-readout").textContent = [
			date(sample.window_end), ...latencySeries.map(([label, field]) => `${label} ${timing(sample[field])}`),
		].join(" · ");
	}

	// Decade ticks from the smallest positive sample to the largest, with an even
	// step. Zero gets its own baseline only when a zero sample is present.
	function logAxis(values, max, top, bottom) {
		const positive = values.filter(value => value > 0);
		const low = Math.floor(Math.log10(Math.min(max, ...positive)));
		const span = Math.max(1, Math.ceil(Math.log10(max)) - low);
		const step = Math.ceil(span / 6);
		const decades = step * Math.ceil(span / step);
		const zero = values.some(value => value === 0);
		const lowest = zero ? bottom - 16 : bottom;
		const yTicks = Array.from({ length: decades / step + 1 }, (_, i) => 10 ** (low + i * step));
		if (zero) yTicks.unshift(0);
		const y = value => value === 0 ? bottom : lowest - (lowest - top) * (Math.log10(value) - low) / decades;
		return { yTicks, y };
	}

	function linearAxis(max, top, bottom) {
		const raw = max / 4;
		const power = 10 ** Math.floor(Math.log10(raw));
		const step = [1, 2, 5, 10].map(factor => factor * power).find(value => value >= raw);
		const upper = step * Math.ceil(max / step);
		const yTicks = Array.from({ length: Math.round(upper / step) + 1 }, (_, i) => i * step);
		return { yTicks, y: value => bottom - (bottom - top) * value / upper };
	}

	function latencyChart(points, scale) {
		const figure = node("figure");
		figure.className = "latency-figure";
		const logarithmic = scale === "log";
		const legend = node("ul");
		legend.className = "latency-legend";
		for (const [index, [label]] of latencySeries.entries()) {
			const item = node("li", label);
			const sample = svg("svg", { width: 26, height: 12, "aria-hidden": "true" });
			sample.append(svg("path", { d: "M0 6H26", class: `latency-series series-${index}` }));
			item.prepend(sample);
			legend.append(item);
		}
		const width = 600, height = 200, left = 72, right = 582, top = 12, bottom = 168;
		const start = points[0]?.window_end ?? 0;
		const end = points.at(-1)?.window_end ?? start;
		const x = time => start === end ? (left + right) / 2 : left + (right - left) * (time - start) / (end - start);
		const values = points.flatMap(point => latencySeries.map(([, field]) => point[field]))
			.filter(value => value != null).map(Number);
		const max = Math.max(1, ...values);
		const { yTicks, y } = logarithmic ? logAxis(values, max, top, bottom) : linearAxis(max, top, bottom);
		const graph = svg("svg", { viewBox: `0 0 ${width} ${height}`, role: "img", "aria-label": `Write latency, ${scale} scale` });
		graph.classList.add("galaxy-chart", "latency-chart");
		const tick = (label, atX, atY, anchor) => {
			const text = svg("text", { x: atX, y: atY, "text-anchor": anchor });
			text.textContent = label;
			return text;
		};
		for (const value of yTicks) {
			// On the log scale zero is the histogram's sub-microsecond bucket, drawn on a
			// separate baseline below the first decade.
			const label = logarithmic && value === 0 ? "< 1 µs" : timing(value);
			graph.append(svg("path", { d: `M${left} ${y(value)} H${right}`, class: "galaxy-axis" }),
				tick(label, left - 8, y(value) + 4, "end"));
		}
		graph.append(svg("path", { d: `M${left} ${top} V${bottom}`, class: "galaxy-axis" }));
		const timeLabel = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit" });
		for (const fraction of points.length ? start === end ? [0] : [0, 0.25, 0.5, 0.75, 1] : []) {
			const time = start + (end - start) * fraction;
			const atX = x(time);
			graph.append(svg("path", { d: `M${atX} ${bottom} v5`, class: "galaxy-axis" }),
				tick(timeLabel.format(time * 1000), atX, bottom + 22, fraction === 1 ? "end" : "middle"));
		}
		for (const [index, [, field]] of latencySeries.entries()) {
			let path = "";
			let previous = null;
			for (const point of points) {
				if (point[field] == null) { previous = null; continue; }
				const atX = x(point.window_end);
				const atY = y(Number(point[field]));
				path += previous != null && point.window_end - previous <= 300 ? `L${atX} ${atY} ` : `M${atX} ${atY} h0.01 `;
				previous = point.window_end;
			}
			graph.append(svg("path", { d: path, class: `latency-series series-${index}` }));
		}
		graph.append(svg("line", { y1: top, y2: bottom, class: "latency-cursor", visibility: "hidden" }));
		latencyPlots.set(graph, { points, x });
		graph.addEventListener("pointermove", event => {
			const pointer = { clientX: event.clientX, clientY: event.clientY };
			latencyPointers.set(graph, pointer);
			showLatencySample(graph, pointer);
		});
		graph.addEventListener("pointerleave", () => {
			latencyPointers.delete(graph);
			graph.querySelector(".latency-cursor").setAttribute("visibility", "hidden");
			graph.parentElement.querySelector(".latency-readout").textContent = latencyPrompt(latencyPlots.get(graph).points);
		});
		const tooltip = node("p", latencyPrompt(points));
		tooltip.className = "latency-readout";
		figure.append(node("figcaption", "Write latency · local time"), legend, graph, tooltip);
		return figure;
	}

	function latencyPrompt(points) {
		return points.length ? "Point to the chart to see the nearest window." : "No samples.";
	}

	function renderWriteTiming(data, kind, view = {}, now = Date.now()) {
		const fragment = document.createDocumentFragment();
		fragment.append(node("h2", "Store write timing"));
		if (data.status !== "available") {
			const status = node("p", statusText[data.status] ?? unknown);
			status.setAttribute("role", "status");
			fragment.append(status);
			return fragment;
		}
		const phases = data.phases.filter(item => item.source_kind === kind).sort((a, b) => a.phase.localeCompare(b.phase));
		if (!phases.length) {
			fragment.append(node("p", "No timing windows have been published."));
			return fragment;
		}
		const section = node("section");
		section.className = "galaxy-card";
		section.append(table(
			["Phase", "Operations/s", "Rows/s", "p50", "p90", "p95", "p99", "Max", "Errors", "Window age"],
			phases.map(({ phase, latest }) => [
				phase, number(latest?.operations_per_second), number(latest?.rows_per_second),
				timing(latest?.p50_micros), timing(latest?.p90_micros), timing(latest?.p95_micros),
				timing(latest?.p99_micros), timing(latest?.max_micros), count(latest?.errors), age(latest?.window_end, now),
			]),
			phases.map(item => item.phase),
			"Latest write timing window by phase",
		));
		const item = phases.find(item => item.phase === view.phase) ?? phases[0];
		const scale = view.scale === "linear" ? "linear" : "log";
		const controls = node("div");
		controls.className = "galaxy-controls";
		controls.append(select("24-hour trend", phases.map(({phase}) => [phase, phase]), item.phase, "phase"),
			select("Latency scale", [["log", "Log"], ["linear", "Linear"]], scale, "scale"));
		const throughput = [];
		for (const point of item.trend) {
			const previous = throughput.at(-1);
			if (previous && point.window_end - previous[0] > 300) throughput.push([previous[0] + 300, null]);
			throughput.push([point.window_end, point.rows_per_second]);
		}
		const details = node("details");
		details.className = "latency-data";
		details.append(node("summary", "Trend data"),
			table(["Window end", "p50", "p90", "p95", "p99", "Max", "Rows/s"], item.trend.map(point => [
				date(point.window_end), timing(point.p50_micros), timing(point.p90_micros), timing(point.p95_micros),
				timing(point.p99_micros), timing(point.max_micros), number(point.rows_per_second),
			]), item.trend.map(point => point.window_end), `Write timing trend for ${item.phase}`));
		const trends = grid(latencyChart(item.trend, scale), chart("Rows/s", throughput, {
			x: date, describe: points => `Latest chart value ${number(points.at(-1)[1])}`,
		}));
		trends.classList.add("timing-charts");
		section.append(controls, trends, details);
		fragment.append(section);
		return fragment;
	}

	// Patch the rendered data without detaching live controls, scroll containers
	// or anchor nodes. Keys keep rows/cards associated with their source when
	// new observations or phases enter the result.
	// Match first, remove what is gone, then move only nodes that are out of
	// order: moving a node blurs focus and resets its scroll position.
	function patchChildren(target, next) {
		const keyed = new Map([...target.children].filter(child => child.dataset?.key != null)
			.map(child => [child.dataset.key, child]));
		const used = new Set();
		const advance = sibling => {
			while (sibling && used.has(sibling)) sibling = sibling.nextSibling;
			return sibling;
		};
		let cursor = target.firstChild;
		const plan = [];
		for (const child of [...next.childNodes]) {
			const key = child.dataset?.key;
			cursor = advance(cursor);
			const match = key == null ? cursor : keyed.get(key);
			if (!match || used.has(match) || match.nodeName !== child.nodeName ||
				(key == null && match.dataset?.key != null) ||
				(match.localName === "canvas" && canvasContents.get(match) !== canvasContents.get(child))) {
				plan.push([child, null]);
				continue;
			}
			used.add(match);
			plan.push([match, child]);
			if (match === cursor) cursor = match.nextSibling;
		}
		for (const child of [...target.childNodes]) if (!used.has(child)) child.remove();
		let at = target.firstChild;
		for (const [placed] of plan) {
			if (placed === at) at = at.nextSibling;
			else target.insertBefore(placed, at);
		}
		for (const [match, child] of plan) {
			if (!child) continue;
			if (match.nodeType === Node.TEXT_NODE) {
				if (match.data !== child.data) match.data = child.data;
			} else {
				patchElement(match, child);
			}
		}
	}

	function patchElement(target, next) {
		if (target.localName === "canvas" || (target.localName === "select" && target.isEqualNode(next))) return;
		for (const attr of [...target.attributes]) {
			if (attr.name !== "open" && !next.hasAttribute(attr.name)) target.removeAttribute(attr.name);
		}
		for (const { name, value } of next.attributes) {
			if (target.getAttribute(name) !== value) target.setAttribute(name, value);
		}
		if (latencyPlots.has(next)) latencyPlots.set(target, latencyPlots.get(next));
		// Read the selection before patching moves options out of the new select.
		const value = next.localName === "select" ? next.value : null;
		patchChildren(target, next);
		if (value != null && target.value !== value) target.value = value;
	}

	const lastPayload = new WeakMap();
	const rendered = new WeakMap();
	const parts = {
		ingest: [["write-timing", "eddn-write-timing", "eddn"]],
		backfill: [["imports", "galaxy-imports"], ["write-timing", "import-write-timing", "import"]],
		galaxy: [["coverage", "galaxy-coverage"]],
	};

	function renderInto(target, now) {
		const { part, kind, data, view } = rendered.get(target);
		const fragment = part === "imports" ? renderImports(data, now)
			: part === "coverage" ? renderCoverage(data, view, now)
			: renderWriteTiming(data, kind, view, now);
		patchChildren(target, fragment);
		const graph = target.querySelector(".latency-chart");
		const pointer = latencyPointers.get(graph);
		if (pointer) showLatencySample(graph, pointer);
	}

	async function refresh(workspace, session, signal, request, parse) {
		await Promise.all(parts[workspace].map(async ([part, id, kind]) => {
			const target = document.getElementById(id);
			let payload, data, failed = false;
			try {
				const response = await request(`/v1/dashboard/galaxy/${part}`, session, {}, signal);
				payload = await response.text();
				data = parse(payload);
			} catch {
				payload = '{"status":"unavailable"}';
				data = { status: "unavailable" };
				failed = true;
			}
			if (signal.aborted) return;
			const now = Date.now();
			// Keep the last good render through a failed or busy read so the layout
			// above the viewport does not collapse; mark it stale instead.
			const keep = lastPayload.has(target) && (failed || data.status === "busy");
			if (failed && keep) target.dataset.stale = "true";
			else delete target.dataset.stale;
			if (payload === lastPayload.get(target) || keep) {
				target.querySelectorAll("[data-observed]").forEach(label => updateAge(label, now));
				return;
			}
			if (!rendered.has(target)) {
				target.addEventListener("change", event => {
					const control = event.target.dataset.galaxyControl;
					if (!control) return;
					rendered.get(target).view[control] = event.target.value;
					renderInto(target, Date.now());
				});
			}
			const view = rendered.get(target)?.view ?? {};
			rendered.set(target, { part, kind, data, view });
			renderInto(target, now);
			lastPayload.set(target, payload);
		}));
	}

	// The renderers are exported for synthetic checks; see docs/EVENT-DASHBOARD.md.
	return { refresh, renderImports, renderCoverage, renderWriteTiming };
})();
