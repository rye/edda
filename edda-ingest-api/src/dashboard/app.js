"use strict";

// JSON IDs can exceed Number.MAX_SAFE_INTEGER. Tokenize literals before parsing;
// string tokens are left untouched, including escaped quotes and embedded digits.
function parseExact(text, stringKeys) {
	return JSON.parse(text.replace(/("(?:[^"\\]|\\.)*")(?:(\s*:\s*)(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?))?|(-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?)/g, (token, key, colon, keyedNumber, bareNumber) => {
		const number = keyedNumber ?? bareNumber;
		if (number && /^-?\d+$/.test(number) &&
			((key && stringKeys?.has(JSON.parse(key))) || !Number.isSafeInteger(Number(number)))) {
			return (key ? key + colon : "") + JSON.stringify(number);
		}
		return token;
	}));
}

const $ = id => document.getElementById(id);
function eventBuffer() {
	return { rows: [], bytes: 0, selected: null, view: "fields", frozen: false, frozenRows: [], total: 0, gaps: 0, evicted: 0, lastArrival: null, serial: 0 };
}
const state = { ...eventBuffer(), session: null, journalLive: false };
const eddn = eventBuffer();
state.eddnRevision = 0;
state.eddnFilter = { scope: "nearby", radius: "50" };
state.outsideRadius = 0;
state.unlocated = 0;
const sourceNames = { collector: "Collector", eddn: "EDDN", derived: "Derived", snapshot: "State" };
function node(tag, className, text) {
	const element = document.createElement(tag);
	if (className) element.className = className;
	if (text !== undefined) element.textContent = text;
	return element;
}
function tell(message, warning = false) {
	$("notice").textContent = message;
	$("notice").classList.toggle("warning", warning);
}
function dateText(value) {
	if (value === null || value === undefined || value === "") return "Not recorded";
	const date = new Date(typeof value === "number" ? value * 1000 : value);
	return Number.isNaN(date.getTime()) ? String(value) : date.toLocaleString();
}
function summary(event) {
	const p = event.payload || {};
	const pieces = [p.StarSystem || p.SystemName || p.systemName, p.StationName || p.stationName, p.BodyName || p.Body, p.Name_Localised || p.Name];
	return pieces.filter(value => typeof value === "string").join(" · ") || (event.source === "eddn" ? "Public observation · worker acknowledged" : event.source === "snapshot" ? "Current derived state · not a new journal entry" : "Private journal observation");
}
function metrics() {
	$("event-count").textContent = state.total.toLocaleString();
	$("gap-count").textContent = state.gaps.toLocaleString();
	$("buffer-count").textContent = `${state.rows.length} retained · ${state.evicted} evicted`;
	$("last-arrival").textContent = state.lastArrival ? `Last arrival ${state.lastArrival.toLocaleTimeString()}` : "No arrivals yet";
}
function addEvent(event, buffer = state) {
	const raw = JSON.stringify(event);
	const size = new TextEncoder().encode(raw).length;
	buffer.total += 1;
	buffer.lastArrival = new Date();
	if (size > 2 * 1024 * 1024) { buffer.gaps += 1; if (buffer === state) metrics(); return; }
	const row = { event, key: ++buffer.serial, size, search: raw.toLowerCase(), arrived: buffer.lastArrival };
	buffer.rows.unshift(row);
	buffer.bytes += size;
	while (buffer.rows.length > 300 || buffer.bytes > 8 * 1024 * 1024) {
		buffer.bytes -= buffer.rows.pop().size;
		buffer.evicted += 1;
	}
	if (buffer === state) metrics();
	scheduleRender(buffer);
}
function scheduleRender(buffer) {
	if (buffer.renderPending || buffer.frozen) return;
	buffer.renderPending = true;
	requestAnimationFrame(() => { buffer.renderPending = false; renderList(buffer); });
}
function renderList(buffer = state) {
	const live = buffer === state;
	const rows = buffer.frozen ? buffer.frozenRows : buffer.rows;
	let visible = rows;
	if (live) {
		const kind = $("kind");
		const selectedKind = kind.value;
		const kinds = [...new Set(rows.map(row => row.event.kind))].sort();
		if (selectedKind !== "all" && !kinds.includes(selectedKind)) kinds.push(selectedKind);
		if (kinds.join("\n") !== [...kind.options].slice(1).map(option => option.value).join("\n")) {
			kind.replaceChildren(new Option("All event types", "all"), ...kinds.map(value => new Option(value, value)));
			kind.value = selectedKind;
		}
		const source = $("source").value;
		const search = $("search").value.trim().toLowerCase();
		visible = rows.filter(row => (source === "all" || row.event.source === source) && (selectedKind === "all" || row.event.kind === selectedKind) && (!search || row.search.includes(search)));
	}
	$(live ? "visible-count" : "eddn-visible-count").textContent = `${visible.length} EVENTS`;
	const list = $(live ? "event-list" : "eddn-event-list");
	const scroll = list.scrollTop;
	const elements = visible.map(row => {
		const event = row.event;
		const button = node("button", `event-row${buffer.selected?.key === row.key ? " selected" : ""}`);
		button.type = "button";
		button.setAttribute("aria-pressed", String(buffer.selected?.key === row.key));
		button.append(node("span", "event-time", row.arrived.toLocaleTimeString([], { hour12: false })));
		const text = node("span");
		const title = node("span", "row-title");
		title.append(node("span", "", event.kind), node("span", `badge ${event.source}`, sourceNames[event.source]));
		text.append(title, node("span", "row-summary", summary(event)));
		button.append(text, node("span", "row-arrow", "↗"));
		button.addEventListener("click", () => { buffer.selected = row; renderDetail(buffer); renderList(buffer); });
		return button;
	});
	if (!elements.length) {
		const empty = node("div", "empty-list");
		empty.append(node("span", "empty-glyph", "⌁"), node("h3", "", rows.length ? "No matching events" : "Listening starts here"), node("p", "", rows.length ? "Try another source, event type, or search term." : live ? "New events appear here while Live events is open." : "Worker-acknowledged observations appear here while Ingest is open."));
		elements.push(empty);
	}
	list.replaceChildren(...elements);
	list.scrollTop = scroll;
}
function fields(value, parent, depth = 0, allowance = { remaining: 1000 }) {
	if (value === null || typeof value !== "object") {
		parent.append(node("span", "field-value", JSON.stringify(value)));
		return;
	}
	for (const [key, child] of Object.entries(value)) {
		if (--allowance.remaining < 0) { parent.append(node("p", "", "Field view limited to 1,000 entries. Use Payload JSON for the full record.")); break; }
		if (child !== null && typeof child === "object" && depth < 12) {
			const detail = node("details");
			detail.open = depth === 0 && Object.keys(child).length < 8;
			detail.append(node("summary", "", `${key} ${Array.isArray(child) ? `[${child.length}]` : `{${Object.keys(child).length}}`}`));
			fields(child, detail, depth + 1, allowance);
			parent.append(detail);
		} else {
			const row = node("div", "field");
			row.append(node("span", "field-name", key), node("span", "field-value", typeof child === "string" ? child : JSON.stringify(child)));
			parent.append(row);
		}
	}
}
function mountDetail(buffer, target) {
	const panel = $("event-detail-template").content.firstElementChild.cloneNode(true);
	const controls = new Map([...panel.querySelectorAll("[id]")].map(element => [element.id, element]));
	for (const element of controls.values()) element.id = `${target}-${element.id}`;
	buffer.detail = name => controls.get(name);
	buffer.detailPanel = panel;
	for (const tab of panel.querySelectorAll("[data-view]")) {
		tab.addEventListener("click", () => { buffer.view = tab.dataset.view; renderDetail(buffer); });
	}
	buffer.detail("copy").addEventListener("click", async () => {
		if (!buffer.selected) return;
		const e = buffer.selected.event;
		try { await navigator.clipboard.writeText(JSON.stringify(buffer.view === "envelope" ? e : e.payload, null, 2)); tell("Selected JSON copied to clipboard."); }
		catch { tell("Clipboard unavailable. Select and copy text from the JSON view.", true); }
	});
	$(target).replaceWith(panel);
}

function renderDetail(buffer) {
	const { detail } = buffer;
	const row = buffer.selected;
	detail("detail-empty").hidden = !!row;
	detail("detail-content").hidden = !row;
	detail("copy").disabled = !row;
	if (!row) return;
	const e = row.event;
	detail("detail-kind").textContent = e.kind;
	detail("detail-source").className = `badge ${e.source}`;
	detail("detail-source").textContent = sourceNames[e.source];
	detail("detail-summary").textContent = summary(e);
	const metadata = {
		"Sequence": e.sequence ?? "Not recorded", "Event ID": e.id ?? "Not recorded",
		"Observed": dateText(e.observed_at), "Received": dateText(e.received_at_unix),
		"Seen here": row.arrived.toLocaleString(), "Processing": e.processing || "Journal feed after ordered reduction",
		"Replay": e.replay == null ? "Unknown · may include worker replay" : e.replay ? "Yes" : "No · live stream",
	};
	if (e.distance_ly != null) metadata["Distance"] = `${Number(e.distance_ly).toFixed(2)} ly · from confirmed position at delivery`;
	detail("detail-meta").replaceChildren(...Object.entries(metadata).flatMap(([key, value]) => [node("dt", "", key), node("dd", "", String(value))]));
	detail("fields").replaceChildren();
	if (buffer.view === "fields") fields(e.payload, detail("fields"));
	detail("fields").hidden = buffer.view !== "fields";
	detail("json").hidden = buffer.view === "fields";
	detail("json").textContent = JSON.stringify(buffer.view === "envelope" ? e : e.payload, null, 2);
	for (const tab of buffer.detailPanel.querySelectorAll("[data-view]")) tab.setAttribute("aria-pressed", String(tab.dataset.view === buffer.view));
}
function handleJournal(message) {
	switch (message.type) {
		case "ready":
			state.journalLive = true;
			$("journal-status").textContent = "Connected";
			$("journal-note").textContent = `Live only · watermark ${message.latest_sequence}`;
			$("connection-dot").classList.add("live");
			$("session-status").textContent = "Receiving live streams";
			break;
		case "event":
			addEvent({ ...message.event, source: message.event.kind === "ExplorationOpportunity" ? "derived" : "collector" });
			break;
		case "snapshot":
			addEvent({ ...message.snapshot, source: "snapshot", kind: message.snapshot.topic, id: `snapshot:${message.snapshot.sequence}`, replay: null, processing: "Current state snapshot", received_at_unix: null });
			break;
		case "lagged":
			state.gaps += Number(message.dropped) || 0;
			metrics();
			tell("Collector feed lagged: some live events were dropped. The archive remains authoritative.", true);
			break;
	}
	window.commanderDashboard?.onJournal(message);
}

// Handles SSE comments, CRLF split across chunks, multi-line data, and UTF-8
// split across reads. Bounds pending text even when a broken peer omits a newline.
async function consumeSSE(body, signal, onMessage, eventFilter) {
	const reader = body.getReader();
	const decoder = new TextDecoder();
	let buffer = "", data = [], event = "";
	const dispatch = () => {
		if (data.length && (!eventFilter || event === eventFilter)) onMessage(parseExact(data.join("\n")));
		data = [];
		event = "";
	};
	try {
		while (!signal.aborted) {
			const { value, done } = await reader.read();
			if (done) throw new Error("Stream closed");
			buffer += decoder.decode(value, { stream: true });
			if (buffer.length > 2 * 1024 * 1024) throw new Error("Event frame exceeds inspector limit");
			let end;
			while ((end = buffer.indexOf("\n")) !== -1) {
				const line = buffer.slice(0, end).replace(/\r$/, "");
				buffer = buffer.slice(end + 1);
				if (!line) dispatch();
				else if (line.startsWith("event:")) event = line.slice(6).replace(/^ /, "");
				else if (line.startsWith("data:")) data.push(line.slice(5).replace(/^ /, ""));
				if (data.reduce((n, part) => n + part.length, 0) > 2 * 1024 * 1024) throw new Error("Event frame exceeds inspector limit");
			}
		}
	} finally { await reader.cancel().catch(() => {}); reader.releaseLock(); }
}
function sleep(ms, signal) {
	return new Promise(resolve => {
		if (signal.aborted) return resolve();
		const finish = () => { clearTimeout(timer); signal.removeEventListener("abort", finish); resolve(); };
		const timer = setTimeout(finish, ms);
		signal.addEventListener("abort", finish, { once: true });
	});
}
async function request(path, session, options = {}, signal = session.controller.signal) {
	const response = await fetchDashboard(path, { ...options, headers: { ...options.headers, ...(session.token ? { Authorization: `Bearer ${session.token}` } : {}) }, signal, cache: "no-store", credentials: "omit", redirect: "error" });
	if (state.session !== session || signal.aborted) throw new DOMException("Session closed", "AbortError");
	if (response.status === 401 || response.status === 403) {
		rememberToken(null);
		disconnect();
		tell("Reader authentication was refused. Enter a valid private-reader token to reconnect.", true);
		throw new Error("Authentication refused");
	}
	if (!response.ok) throw new Error(`HTTP ${response.status}`);
	return response;
}
async function journalLoop(session, signal) {
	let delay = 1000, connectedBefore = false;
	while (!signal.aborted) {
		try {
			$("journal-status").textContent = "Connecting";
			const response = await request("/v1/dashboard/events", session, {}, signal);
			if (!response.headers.get("content-type")?.includes("text/event-stream")) throw new Error("Expected an event stream");
			if (connectedBefore) tell("Collector stream reconnected at a new live watermark. Offline activity is not replayed.", true);
			connectedBefore = true;
			await consumeSSE(response.body, signal, message => { if (!signal.aborted && state.session === session) { delay = 1000; handleJournal(message); } });
		} catch (error) {
			if (signal.aborted) break;
			state.journalLive = false;
			$("connection-dot").classList.remove("live");
			$("session-status").textContent = "Collector reconnecting";
			$("journal-status").textContent = "Reconnecting";
			$("journal-note").textContent = `${error.message} · retry in ${delay / 1000}s`;
			await sleep(delay, signal);
			delay = Math.min(delay * 2, 30000);
		}
	}
}
function eddnSettings() {
	return { ...state.eddnFilter, revision: state.eddnRevision };
}
function applyEddnBatch(batch) {
	$("eddn-queue").textContent = batch.through == null ? "" : `Worker ACK ${batch.through} · ${batch.pending} pending`;
	if (batch.status === "center_unavailable") {
		$("eddn-status").textContent = "Waiting for location";
		$("eddn-note").textContent = "No confirmed commander coordinates";
		$("eddn-filter-note").textContent = "Nearby EDDN waits for a confirmed location.";
		return;
	}
	const filter = batch.filter || {};
	state.outsideRadius += Number(filter.outside_radius) || 0;
	state.unlocated += Number(filter.unlocated) || 0;
	$("eddn-filter-count").textContent = `${state.outsideRadius.toLocaleString()} outside radius · ${state.unlocated.toLocaleString()} unlocated · excluded before delivery`;
	const location = filter.location?.system_name || "last confirmed position";
	const lookup = filter.lookup_status === "not_configured" ? " · galaxy reader not configured" : filter.lookup_status === "unavailable" ? " · galaxy lookup unavailable" : "";
	$("eddn-filter-note").textContent = filter.scope === "all" ? "All EDDN enabled" : `Within ${filter.radius_ly} ly of ${location}${filter.transport_gap ? " · journal transport gap" : ""}${lookup}`;
	$("eddn-status").textContent = batch.has_more ? "Catching up" : "Observing";
	$("eddn-note").textContent = batch.has_more ? `${batch.pending} queue records remain · reading consecutive pages` : "Worker liveness unknown";
	if (batch.reset) tell("EDDN worker watermark moved backward. Inspector reset to its current position; replay status is unknown.", true);
	if (batch.skipped) {
		eddn.gaps += Number(batch.skipped);
		$("eddn-gaps").textContent = `${eddn.gaps.toLocaleString()} inspection gaps this session`;
		const reasons = Object.entries(batch.skip_reasons || {}).map(([reason, count]) => `${count} ${reason}`).join(", ");
		tell(`EDDN queue records unavailable: ${reasons || batch.skipped}. These are inspection gaps; outside-radius and unlocated events are counted separately.`, true);
	}
	for (const event of batch.events) addEvent(event, eddn);
}
async function eddnLoop(session, signal) {
	let delay = 1000;
	while (!signal.aborted) {
		try {
			const settings = eddnSettings();
			const params = new URLSearchParams({ scope: settings.scope, radius_ly: settings.radius });
			if (session.eddnCursor != null) params.set("after", session.eddnCursor);
			const response = await request(`/v1/dashboard/eddn?${params}`, session, {}, signal);
			const batch = parseExact(await response.text());
			if (state.session !== session || signal.aborted) break;
			// A response for a superseded radius must not populate the new view.
			if (settings.revision !== state.eddnRevision) continue;
			if (batch.status === "not_configured") {
				$("eddn-status").textContent = "Not configured";
				$("eddn-note").textContent = "Requires --dashboard-sync-dir";
				return;
			}
			applyEddnBatch(batch);
			if (batch.next_after !== undefined) session.eddnCursor = batch.next_after;
			delay = batch.has_more ? 100 : 1000;
		} catch (error) {
			if (signal.aborted) break;
			$("eddn-status").textContent = "Unavailable";
			$("eddn-note").textContent = `${error.message} · retrying`;
			delay = Math.min(delay * 2, 30000);
		}
		await sleep(delay, signal);
	}
}
function changeEddnFilter() {
	const scope = $("eddn-scope").value;
	if (scope === "nearby" && !$("eddn-radius").checkValidity()) { $("eddn-radius").reportValidity(); return; }
	state.eddnFilter = { scope, radius: scope === "all" ? state.eddnFilter.radius : $("eddn-radius").value };
	state.eddnRevision += 1;
	state.outsideRadius = 0; state.unlocated = 0;
	$("eddn-radius").disabled = $("eddn-scope").value === "all";
	$("eddn-filter-count").textContent = "0 outside radius · 0 unlocated";
	$("eddn-filter-note").textContent = "Filter updated · applies to the next EDDN page";
	// Remove rows admitted under the previous filter.
	eddn.rows = [];
	eddn.bytes = 0;
	eddn.selected = null;
	renderList(eddn);
	renderDetail(eddn);
}
for (const id of ["eddn-scope", "eddn-radius"]) $(id).addEventListener("change", changeEddnFilter);
function disconnect() {
	state.workspaceController?.abort();
	state.pendingMaintenance = null;
	$("maintenance-apply").disabled = true;
	if (state.session) { state.session.controller.abort(); state.session.token = ""; }
	state.session = null;
	window.voiceDashboard?.syncSession();
	state.journalLive = false;
	$("connection-dot").classList.remove("live");
	$("session-status").textContent = "Disconnected";
	$("journal-status").textContent = "Offline";
	$("eddn-status").textContent = "Offline";
	$("journal-note").textContent = "Connection closed";
	$("eddn-note").textContent = "Connection closed";
	$("eddn-queue").textContent = "";
	$("eddn-gaps").textContent = "";
	eddn.gaps = 0;
	$("connect").hidden = false;
	$("disconnect").hidden = true;
	$("token").disabled = false;
	$("token").value = "";
	window.commanderDashboard?.onSessionChange();
}
function rememberToken(token) {
	try { if (token) localStorage.setItem("edda.readerToken",token); else localStorage.removeItem("edda.readerToken"); } catch { /* Private browsing may disable persistence. */ }
}
function startSession(token = "") {
	disconnect();
	const session = { token, controller: new AbortController() };
	state.session = session;
	window.voiceDashboard?.syncSession();
	$("token").disabled = true;
	$("connect").hidden = true;
	$("disconnect").hidden = false;
	$("session-status").textContent = "Connecting";
	tell("Live-only session. The list uses browser arrival time; event details preserve source timestamps. No historical replay.");
	// The collector stream is live-only and feeds Commander refreshes, so it
	// runs for the whole session regardless of the visible tab.
	void journalLoop(session, session.controller.signal);
	startWorkspaceReads();
	window.commanderDashboard?.onSessionChange();
}
$("connection-form").addEventListener("submit", event => {
	event.preventDefault();
	const token = $("token").value.trim();
	if (!state.trustedDevices && !token) return;
	if (!state.trustedDevices) rememberToken($("remember-reader").checked ? token : null);
	startSession(token);
});
$("forget-reader").addEventListener("click",()=>{rememberToken(null);disconnect();tell("Saved reader token removed from this device.");});
async function initializeAccess() {
	if (state.session) return;
	const response = await fetchDashboard("/dashboard/session", { cache: "no-store", credentials: "omit", redirect: "error" }).catch(() => {
		// Retry bootstrap when the app opens from cache before the API is back.
		setTimeout(initializeAccess, 5000);
	});
	if (!response?.ok) return;
	try {
		const config = await response.json();
		if (state.session) return;
		state.trustedDevices = config.trusted_devices === true;
		if (state.trustedDevices) {
			rememberToken(null);
			$("connection-form").classList.add("trusted");
			document.querySelector('label[for="token"]').textContent = "Trusted-device access";
			$("token").required = false;
			$("token-note").textContent = "Your local dashboard connects automatically";
			$("connect").textContent = "Reconnect";
			startSession();
		} else {
			let token;try{token=localStorage.getItem("edda.readerToken");}catch{}
			if(token) startSession(token);
		}
	} catch { /* Keep manual access available when bootstrap is unavailable. */ }
}
$("disconnect").addEventListener("click", () => { disconnect(); tell("Disconnected. Retained events remain visible until cleared or this page is closed."); });
for (const id of ["search", "source", "kind"]) $(id).addEventListener(id === "search" ? "input" : "change", () => renderList());
$("pause").addEventListener("click", () => {
	state.frozen = !state.frozen;
	state.frozenRows = state.frozen ? state.rows.slice() : [];
	$("pause").textContent = state.frozen ? "Resume list" : "Freeze list";
	$("pause").setAttribute("aria-pressed", String(state.frozen));
	$("freeze-note").textContent = state.frozen ? "FROZEN · INTAKE CONTINUES" : "LIVE VIEW";
	renderList();
});
$("clear").addEventListener("click", () => {
	state.rows = []; state.frozenRows = []; state.bytes = 0; state.selected = null;
	metrics(); renderList(); renderDetail(state);
});
window.addEventListener("pagehide", disconnect);
mountDetail(state, "event-detail");
mountDetail(eddn, "eddn-detail");
renderList();
renderList(eddn);

function bytesText(value) {
	let number=Number(value || 0);const units=["B","KiB","MiB","GiB","TiB"];
	let unit=0;while(number>=1024&&unit<units.length-1){number/=1024;unit++;}
	return `${number.toFixed(unit ? 2 : 0)} ${units[unit]}`;
}
function storageMetric(label,value,note) {
	const card=node("div","metric");card.append(node("span","metric-label",label),node("strong","",value),node("span","",note));return card;
}
function latestDate(...values) { return values.filter(Boolean).sort((a,b)=>new Date(b)-new Date(a))[0] || null; }
function renderStorage(snapshot) {
	state.storageSnapshot=snapshot;
	if(snapshot.status!=="available") {
		$("storage-status").textContent="Database monitoring is not configured. Set dashboard_database and dashboard_maintenance_user in the API configuration.";
		return;
	}
	const db=snapshot.database,activity=snapshot.activity;
	$("storage-status").textContent=`${db.name} · sampled ${dateText(snapshot.sampled_at_unix)} · maintenance login ${db.maintenance_user}`;
	const tables=snapshot.tables;
	$("storage-activity").textContent=`${db.connections} connections · ${activity.autovacuum} autovacuum workers · cache hits ${db.cache_hit_ratio == null ? "unknown" : (Number(db.cache_hit_ratio)*100).toFixed(2)+"%"} · ${db.deadlocks} deadlocks since stats reset · reset ${dateText(db.stats_reset)}`;
	$("storage-metrics").replaceChildren(
		storageMetric("DATABASE SIZE",bytesText(db.size_bytes),"All database schemas · excludes WAL"),
		storageMetric("GALAXY TABLES + TOAST",bytesText(tables.reduce((sum,t)=>sum+Number(t.table_bytes),0)),"Includes TOAST storage"),
		storageMetric("GALAXY INDEXES",bytesText(tables.reduce((sum,t)=>sum+Number(t.index_bytes),0)),"Added once to table storage"),
		storageMetric("DATABASE ACTIVITY",`${activity.active} active`,`${activity.waiting} lock waits · ${activity.idle_in_transaction} idle transactions`)
	);
	$("storage-accounting").textContent=snapshot.accounting;
	$("storage-tables").replaceChildren(...tables.map(t=>{
		const row=node("tr");
		for(const value of [t.name,bytesText(t.table_bytes),bytesText(t.index_bytes),bytesText(t.total_bytes),Number(t.live_rows_estimate).toLocaleString(),Number(t.dead_rows_estimate).toLocaleString(),dateText(latestDate(t.last_autovacuum,t.last_vacuum)),dateText(latestDate(t.last_autoanalyze,t.last_analyze))])row.append(node("td","",value));
		return row;
	}));
	$("storage-indexes").replaceChildren(...snapshot.indexes.map(index=>{
		const row=node("tr");for(const value of [index.name,index.table,bytesText(index.bytes),Number(index.scans).toLocaleString()])row.append(node("td","",value));return row;
	}));
}
async function storageOnce(session, signal = state.workspaceController?.signal) {
	if (!session || !signal || signal.aborted || state.storageBusy === signal) return;
	state.storageBusy = signal;
	try {
		const response = await request("/v1/dashboard/database", session, {}, signal);
		const value = parseExact(await response.text());
		if (!signal.aborted && state.session === session) renderStorage(value);
	} catch (error) {
		if (!signal.aborted) $("storage-status").textContent = `Database snapshot unavailable (${error.message}). Previous measurements may be stale.`;
	} finally {
		if (state.storageBusy === signal) state.storageBusy = null;
	}
}
async function pollWorkspace(read, interval, signal) {
	while (!signal.aborted) {
		if (!document.hidden) await read();
		await sleep(interval, signal);
	}
}
const workspaceViews = ["events", "commander", "ingest", "backfill", "galaxy", "storage"];
function startWorkspaceReads() {
	state.workspaceController?.abort();
	const session = state.session;
	if (!session) return;
	const controller = new AbortController();
	state.workspaceController = controller;
	const { signal } = controller;
	const view = state.workspaceView;
	if (view === "ingest") void eddnLoop(session, signal);
	if (view === "storage") void pollWorkspace(() => storageOnce(session, signal), 10000, signal);
	if (["ingest", "backfill", "galaxy"].includes(view)) {
		void pollWorkspace(() => GalaxyDashboard.refresh(view, session, signal, request, parseExact), 5000, signal);
	}
}
function showWorkspace() {
	const hash = location.hash.slice(1);
	const view = workspaceViews.includes(hash) ? hash : "events";
	if (state.workspaceView === view) return;
	state.workspaceView = view;
	for (const name of workspaceViews) {
		$(name+"-view").hidden = name !== view;
		$("view-"+name).setAttribute("aria-pressed", String(name === view));
	}
	startWorkspaceReads();
	window.commanderDashboard?.onVisibilityChange();
}
for (const view of workspaceViews) $("view-"+view).addEventListener("click", () => { location.hash = view; });
window.addEventListener("hashchange", showWorkspace);
showWorkspace();
$("storage-refresh").addEventListener("click", () => void storageOnce(state.session));
function clearMaintenancePreview() {
	state.pendingMaintenance=null;$("maintenance-apply").disabled=true;
	$("maintenance-status").textContent="Preview the selected operation before applying it.";
}
function maintenanceSettings() {
	const action=$("maintenance-action").value;
	if(action==="vacuum"||action==="analyze")return {action,table:$("maintenance-table").value};
	if(!$("maintenance-limit").checkValidity()){$("maintenance-limit").reportValidity();return null;}
	return {action,limit:Number($("maintenance-limit").value)};
}
$("maintenance-action").addEventListener("change",()=>{
	const action=$("maintenance-action").value;const table=action==="vacuum"||action==="analyze";
	$("maintenance-table-label").hidden=!table;$("maintenance-limit-label").hidden=table;
	$("maintenance-limit").max=action==="compact_baseline"?"5":"10000";
	$("maintenance-limit").value=action==="compact_baseline"?"1":"1000";
	clearMaintenancePreview();
});
for(const id of ["maintenance-table","maintenance-limit"])$(id).addEventListener("change",clearMaintenancePreview);
async function performMaintenance(apply) {
	const session=state.session;
	if(!session){$("maintenance-status").textContent="Connect to the dashboard first.";return;}
	const operation=apply?state.pendingMaintenance:maintenanceSettings();if(!operation)return;
	if(apply&&JSON.stringify(operation)!==JSON.stringify(maintenanceSettings())){clearMaintenancePreview();return;}
	$("maintenance-preview").disabled=true;$("maintenance-apply").disabled=true;
	$("maintenance-status").textContent=apply?"Running the previewed maintenance operation…":"Preparing a bounded maintenance preview…";
	try {
		const response=await request("/v1/dashboard/maintenance",session,{method:"POST",headers:{"Content-Type":"application/json"},body:JSON.stringify({...operation,apply})});
		const result=parseExact(await response.text());if(state.session!==session)return;
		$("maintenance-result").hidden=false;$("maintenance-result").textContent=JSON.stringify(result,null,2);
		state.pendingMaintenance=apply?null:operation;
		$("maintenance-apply").disabled=apply;
		$("maintenance-status").textContent=apply?"Operation completed. Refresh storage to inspect the result; PostgreSQL row estimates may update asynchronously.":"Preview ready. Review the affected table, batch limit, and effect before applying.";
		if(apply)await storageOnce(session);
	} catch(error) {
		state.pendingMaintenance=null;
		$("maintenance-status").textContent=`Maintenance request failed (${error.message}). Refresh database state before retrying: a cancelled request may have completed. No automatic retry.`;
	} finally {$("maintenance-preview").disabled=false;}
}
$("maintenance-preview").addEventListener("click",()=>void performMaintenance(false));
$("maintenance-apply").addEventListener("click",()=>void performMaintenance(true));
void initializeAccess();
