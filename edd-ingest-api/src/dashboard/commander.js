"use strict";

window.commanderDashboard = (() => {
	const sections = {
		context: renderLocation,
		inventory: renderInventory,
		opportunities: renderOpportunities,
		"body-context": renderBodies,
	};
	const stringKeys = new Set([
		"system_address", "body_id", "sequence", "source_sequence",
		"evidence_change_sequence", "received_through", "processed_through",
	]);
	const relevantEvents = new Set([
		"Location", "FSDJump", "CarrierJump", "StartJump", "Docked",
		"Materials", "MaterialCollected", "MaterialDiscarded", "MaterialTrade",
		"Synthesis", "EngineerCraft", "MissionCompleted",
		"Scan", "FSSDiscoveryScan", "FSSBodySignals", "SAASignalsFound", "SAAScanComplete",
		"ApproachBody", "Touchdown", "Liftoff", "LeaveBody", "SupercruiseExit",
		"ExplorationOpportunity",
	]);
	const eventDelay = 1000;
	const pollDelay = 60000;
	let timer, inFlight, refreshSoon = false;

	function display(value) {
		if (value == null) return "Unknown";
		if (value === true) return "Yes";
		if (value === false) return "No";
		return String(value);
	}

	function label(value, labels = {}) {
		return typeof value === "string" ? (Object.hasOwn(labels, value) ? labels[value] : value.replaceAll("_", " ")) : "Unknown";
	}

	function age(seconds, status) {
		if (seconds != null && (status == null || status === "known")) return `${seconds} s`;
		if (status === "future_timestamp") return "Unknown (future timestamp)";
		if (status === "out_of_range") return "Unknown (out of range)";
		return "Unknown";
	}

	function gap(value) {
		return value === true ? "Incomplete (gap detected)" : display(value);
	}

	function fields(entries) {
		const list = node("dl");
		for (const [name, value] of entries) {
			list.append(node("dt", "", name), node("dd", "", display(value)));
		}
		return list;
	}

	function evidenceFields(evidence) {
		return [
			["Source", label(evidence?.source, { private_journal: "Private journal" })],
			["Source time", evidence?.source_time_status === "invalid" ? "Unknown (invalid timestamp)" : evidence?.observed_at],
			["Source age", age(evidence?.source_age_seconds, evidence?.source_age_status)],
			["Receipt age", age(evidence?.receipt_age_seconds, evidence?.receipt_age_status)],
			["Stale under source-age policy", evidence?.stale],
		];
	}

	function renderLocation(target, view) {
		const location = view.confirmed_location;
		const warnings = Array.isArray(view.warnings)
			? view.warnings.length ? view.warnings.join(", ") : "None reported"
			: "Unknown";
		target.append(fields([
			["System", location?.system_name],
			["System address", location?.system_address],
			["Coordinates (ly)", location?.star_pos_ly?.map(display).join(", ")],
			["Location confidence", label(view.location_confidence, {
				unknown: "Unknown",
				incomplete_prefix: "Incomplete",
				last_confirmed_observation: "Last confirmed observation",
			})],
			...evidenceFields(location?.observation),
			["Transport gap", gap(view.transport_gap)],
			["Parser version", view.parser_version],
			["Unsupported events", view.unknown_events],
			["Malformed events", view.malformed_events],
			["Parser warnings", warnings],
		]));
	}

	function renderInventory(target, view, openCategories) {
		for (const category of ["Raw", "Manufactured", "Encoded"]) {
			const status = view.category_status?.[category];
			const completeness = status?.confidence === "incomplete" || status?.complete === false ||
				view.category_complete?.[category] === false || view.transport_gap === true
				? "Incomplete"
				: status?.confidence === "complete_applied_prefix" || status?.complete === true ||
					view.category_complete?.[category] === true ? "Complete for applied journal" : "Unknown";
			const materials = view.materials?.[category];
			const counts = materials == null ? null : Object.entries(materials);
			const summary = counts == null ? "Not observed" : counts.length === 0 ? "Observed empty" : "";
			const details = node("details");
			details.dataset.category = category;
			details.open = openCategories.get(category) ?? Boolean(counts?.length);
			details.append(node("summary", "", [category, completeness, summary].filter(Boolean).join(" · ")));
			details.append(fields([
				["Source age", age(status?.source_age_seconds, status?.source_age_status)],
				["Receipt age", age(status?.receipt_age_seconds, status?.receipt_age_status)],
				["Stale under source-age policy", status?.stale],
			]));
			if (counts?.length) details.append(fields(counts));
			target.append(details);
		}
	}

	function renderOpportunities(target, view) {
		target.append(fields([
			["System address", view.system_address],
			["Transport gap", gap(view.transport_gap)],
		]));
		if (view.system_address == null || !Array.isArray(view.opportunities)) {
			target.append(node("p", "", "Not observed"));
		} else if (view.opportunities.length === 0) {
			target.append(node("p", "", "No opportunities reported for this system."));
		}
		for (const item of view.opportunities ?? []) {
			target.append(node("h3", "", display(item.body_name)), fields([
				["Body ID", item.body_id],
				["Biological signals", item.biological_signals],
				["Reported mapped", item.was_mapped],
				["Footfall", label(item.footfall_status, {
					reported_present: "Reported present",
					reported_absent: "Reported absent",
					unreliable_populated_system: "Unreliable in populated system",
					unknown_population: "Unknown population",
					unknown: "Unknown",
				})],
				["Source time", item.observed_at],
			]));
			if (item.explanation) target.append(node("p", "", item.explanation));
		}
		if (view.caveat) target.append(node("p", "", view.caveat));
	}

	function renderBodies(target, view) {
		const coverage = view.journal_coverage;
		target.append(fields([
			["System", view.system?.system_name],
			["System address", view.system?.system_address],
			["Transport gap", gap(view.transport_gap)],
			["Journal coverage", coverage?.complete === false ? "Incomplete" : display(coverage?.complete)],
			["Coverage truncated", coverage?.truncated],
			["Selected target", view.selected_target?.status === "unsupported" ? "Not observed by journal" : "Unknown"],
		]));
		for (const [title, body] of [["Current body", view.current_body], ["Last scanned body", view.last_scanned_body]]) {
			target.append(node("h3", "", title));
			if (body == null) {
				target.append(node("p", "", "Not observed"));
				continue;
			}
			target.append(fields([
				["Name", body.body_name ?? body.dossier?.body_name],
				["Body ID", body.identity?.body_id ?? body.body_id],
				["Reference basis", label(body.basis)],
				...evidenceFields(body.evidence?.observation),
			]));
			const scan = body.dossier?.scan;
			if (scan == null) {
				target.append(node("p", "", "Scan not observed"));
			} else {
				target.append(fields([
					["Planet class", scan.planet_class],
					["Star type", scan.star_type],
					["Landable", scan.landable],
					["Atmosphere type", scan.atmosphere_type],
					["Temperature (K)", scan.temperature_k],
					["Distance from arrival (ls)", scan.distance_from_arrival_ls],
					["Reported discovered", scan.was_discovered],
					["Reported mapped", scan.was_mapped],
					["Reported footfall", scan.was_footfalled],
					["Scan source age", age(scan.evidence?.observation?.source_age_seconds, scan.evidence?.observation?.source_age_status)],
					["Scan receipt age", age(scan.evidence?.observation?.receipt_age_seconds, scan.evidence?.observation?.receipt_age_status)],
				]));
			}
			const reports = body.dossier?.signal_reports;
			if (!reports?.length) target.append(node("p", "", "Signal reports not observed"));
			for (const report of reports ?? []) {
				target.append(node("p", "", `Signals · ${display(report.evidence?.event_kind)}${report.truncated ? " · Incomplete (truncated)" : ""}`));
				if (report.signals == null) target.append(node("p", "", "Signal counts unknown"));
				else if (!report.signals.length) target.append(node("p", "", "Observed empty signal report"));
				else target.append(fields(report.signals.map(signal => [
					signal.display_name ?? signal.canonical_type ?? signal.category ?? "Unknown signal", signal.count,
				])));
			}
		}
	}

	// The same data-to-DOM entry point serves fetched and synthetic payloads.
	function render(payloads) {
		for (const [name, renderSection] of Object.entries(sections)) {
			const target = $("commander-" + name);
			const openCategories = new Map([...target.querySelectorAll("details")].map(details => [details.dataset.category, details.open]));
			target.replaceChildren();
			if (payloads[name] == null) target.append(node("p", "", "Unavailable"));
			else renderSection(target, payloads[name], openCategories);
		}
	}

	function visible() {
		return !$("commander-view").hidden && !document.hidden;
	}

	function cancelRefresh() {
		clearTimeout(timer);
		inFlight?.abort();
		inFlight = null;
		refreshSoon = false;
	}

	async function refresh() {
		const session = state.session;
		if (!session || !visible() || inFlight) return;
		const controller = new AbortController();
		inFlight = controller;
		refreshSoon = false;
		const results = await Promise.allSettled(Object.keys(sections).map(async name => {
			const response = await request(`/v1/dashboard/commander/${name}`, session, {}, controller.signal);
			return [name, parseExact(await response.text(), stringKeys)];
		}));
		if (controller.signal.aborted || state.session !== session || !visible()) return;
		inFlight = null;
		const responses = results.filter(result => result.status === "fulfilled");
		render(Object.fromEntries(responses.map(result => result.value)));
		$("commander-status").textContent = responses.length === results.length
			? "Updated " + new Date().toLocaleTimeString()
			: "Some commander data is unavailable. Retrying automatically.";
		timer = setTimeout(refresh, refreshSoon ? eventDelay : pollDelay);
	}

	function onVisibilityChange() {
		if (!visible()) cancelRefresh();
		else if (state.session && !inFlight) {
			clearTimeout(timer);
			void refresh();
		}
	}

	function onSessionChange() {
		cancelRefresh();
		for (const name of Object.keys(sections)) $("commander-" + name).replaceChildren();
		$("commander-status").textContent = state.session ? "Loading commander state…" : "Connect to view commander state.";
		onVisibilityChange();
	}

	function onJournal(message) {
		if (!visible() || !state.session || refreshSoon) return;
		if (message.type !== "snapshot" && message.type !== "lagged" &&
			!(message.type === "event" && relevantEvents.has(message.event.kind))) return;
		refreshSoon = true;
		if (!inFlight) {
			clearTimeout(timer);
			timer = setTimeout(refresh, eventDelay);
		}
	}

	document.addEventListener("visibilitychange", onVisibilityChange);
	return { render, onJournal, onVisibilityChange, onSessionChange };
})();
