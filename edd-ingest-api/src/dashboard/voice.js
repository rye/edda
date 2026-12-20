(() => {
	"use strict";

	const endpoint = "/v1/dashboard/announcements";
	const rateKey = "eddington.voiceRate";
	const ledgerKey = "eddington.voiceSpoken";
	const maxSpoken = 512;
	const maxQueue = 64;
	const now = () => Math.floor(Date.now() / 1000);

	function read(key) {
		try { return localStorage.getItem(key); } catch { return null; }
	}
	function write(key, value) {
		try { localStorage.setItem(key, value); } catch { /* Memory-only when storage is unavailable. */ }
	}
	function claimSpoken(id, at) {
		let rows;
		try { rows = JSON.parse(read(ledgerKey)); } catch { rows = null; }
		rows = Array.isArray(rows) ? rows.slice(-maxSpoken) : [];
		if (rows.some(row => Array.isArray(row) && row[0] === id)) return false;
		rows.push([id, at]);
		write(ledgerKey, JSON.stringify(rows.slice(-maxSpoken)));
		return true;
	}

	// The injected backend runs one utterance and reports completion or error.
	// No DOM, transport or browser storage is needed to exercise the player.
	function createPlayer(backend, { clock = now, claim = () => true, lock = task => task(), rate = () => 1 } = {}) {
		const queue = [];
		const attempted = new Map();
		let active = null;

		function finish(item) {
			if (active !== item) return;
			clearTimeout(item.timeout);
			active = null;
			pump();
		}
		function cancel() {
			if (!active) return;
			const item = active;
			clearTimeout(item.timeout);
			active = null;
			if (item.started) backend.cancel();
		}
		function play(item) {
			item.started = true;
			item.timeout = setTimeout(() => {
				if (active !== item) return;
				cancel();
				pump();
			}, 30000);
			backend.speak(item.text, rate(), () => finish(item));
		}
		function pump() {
			while (!active && queue.length) {
				const item = queue.shift();
				if (item.test) {
					active = item;
					try { play(item); } catch { finish(item); }
					continue;
				}
				if (item.expires_at < clock() || attempted.has(item.id)) continue;
				active = item;
				const start = () => {
					if (active !== item) return;
					if (item.expires_at < clock() || !claim(item.id, clock())) return finish(item);
					attempted.set(item.id, clock());
					if (attempted.size > maxSpoken) attempted.delete(attempted.keys().next().value);
					play(item);
				};
				try {
					Promise.resolve(lock(start)).catch(() => finish(item));
				} catch { finish(item); }
			}
		}
		return {
			handleCommand(cmd) {
				if (!cmd || typeof cmd.id !== "string" || !cmd.id || cmd.id.length > 512) return;
				if (cmd.type === "retract") {
					const index = queue.findIndex(item => item.id === cmd.id);
					if (index !== -1) queue.splice(index, 1);
					if (active?.id === cmd.id) cancel();
					pump();
					return;
				}
				if (cmd.type !== "speak" || typeof cmd.text !== "string" || !cmd.text || cmd.text.length > 800
					|| !Number.isSafeInteger(cmd.expires_at) || cmd.expires_at < clock()
					|| (cmd.priority !== 0 && cmd.priority !== 1)
					|| active?.id === cmd.id || attempted.has(cmd.id) || queue.some(item => item.id === cmd.id)) return;
				if (queue.length === maxQueue) {
					const routine = queue.findIndex(item => item.priority === 0);
					if (routine !== -1) queue.splice(routine, 1);
					else if (cmd.priority === 1) queue.shift();
					else return;
				}
				const routine = cmd.priority === 1 ? queue.findIndex(item => item.priority === 0) : -1;
				queue.splice(routine === -1 ? queue.length : routine, 0, { ...cmd });
				pump();
			},
			clear() {
				queue.length = 0;
				cancel();
			},
			testVoice() {
				const item = { text: "Eddington dashboard voice is ready." };
				if (active) {
					if (queue.length < maxQueue && !queue.some(queued => queued.test)) {
						queue.push({ ...item, test: true, priority: 0 });
					}
					return;
				}
				active = item;
				try { play(item); } catch { finish(item); }
			}
		};
	}

	const enabled = document.getElementById("voice-enabled");
	const rateInput = document.getElementById("voice-rate");
	const test = document.getElementById("voice-test");
	const status = document.getElementById("voice-status");
	const synth = window.speechSynthesis;
	const supported = !!synth && typeof window.SpeechSynthesisUtterance === "function";
	function normalizeRate(value) {
		const number = Number(value);
		return Number.isFinite(number) && number >= 0.5 && number <= 2 ? number : 1;
	}
	rateInput.value = normalizeRate(read(rateKey));
	enabled.checked = false;
	enabled.disabled = test.disabled = rateInput.disabled = !supported;
	if (!supported) status.textContent = "Speech unavailable in this browser";

	const backend = {
		speak(text, rate, done) {
			const utterance = new SpeechSynthesisUtterance(text);
			utterance.rate = rate;
			utterance.onend = done;
			utterance.onerror = event => {
				// Cancellation after a retraction or reconnect is not a speech failure.
				if (event.error !== "interrupted" && event.error !== "canceled") {
					status.textContent = "Speech unavailable. Try Test voice.";
				}
				done();
			};
			synth.speak(utterance);
		},
		cancel() { synth.cancel(); }
	};
	const player = createPlayer(backend, {
		claim: claimSpoken,
		lock: task => navigator.locks ? navigator.locks.request(ledgerKey, task) : task(),
		rate: () => normalizeRate(rateInput.value),
	});
	let stream = null;

	function consumeSocket(signal, onMessage) {
		return new Promise((resolve, reject) => {
			const url = new URL(endpoint + "/ws", location.href);
			url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
			const socket = new WebSocket(url);
			const abort = () => {
				socket.close();
				resolve();
			};
			signal.addEventListener("abort", abort, { once: true });
			socket.onmessage = event => {
				if (signal.aborted) return;
				try { if (typeof event.data === "string") onMessage(parseExact(event.data)); }
				catch { socket.close(); }
			};
			socket.onclose = () => {
				signal.removeEventListener("abort", abort);
				reject(new Error("Voice stream closed"));
			};
		});
	}

	async function listen(session, signal) {
		let delay = 1000;
		while (!signal.aborted) {
			const started = Date.now();
			try {
				status.textContent = "Connecting voice";
				const onMessage = message => {
					if (signal.aborted) return;
					if (message.type === "ready") status.textContent = "Voice connected";
					else player.handleCommand(message);
				};
				if (state.trustedDevices) {
					await consumeSocket(signal, onMessage);
				} else {
					const response = await request(endpoint, session, {}, signal);
					if (!response.headers.get("content-type")?.includes("text/event-stream")) throw new Error("Expected an announcement stream");
					await consumeSSE(response.body, signal, onMessage, "announcement");
				}
				// A stream that ends cleanly still waits before reconnecting.
				if (!signal.aborted) {
					status.textContent = "Reconnecting voice";
					await sleep(1000, signal);
				}
			} catch {
				if (signal.aborted) break;
				player.clear();
				if (Date.now() - started >= 30000) delay = 1000;
				status.textContent = "Reconnecting voice";
				await sleep(delay, signal);
				delay = Math.min(delay * 2, 30000);
			}
		}
	}

	function syncSession() {
		stream?.abort();
		stream = null;
		player.clear();
		if (!supported) return;
		if (!enabled.checked || !state.session) {
			status.textContent = enabled.checked ? "Connect to receive voice announcements" : "";
			return;
		}
		stream = new AbortController();
		void listen(state.session, stream.signal);
	}

	enabled.addEventListener("change", () => {
		if (enabled.checked) synth.resume();
		syncSession();
	});
	rateInput.addEventListener("change", () => {
		rateInput.value = normalizeRate(rateInput.value);
		write(rateKey, rateInput.value);
	});
	test.addEventListener("click", () => {
		synth.resume();
		// Start synchronously in the user gesture, including while offline.
		player.testVoice();
	});
	window.voiceDashboard = { createPlayer, syncSession };
})();
