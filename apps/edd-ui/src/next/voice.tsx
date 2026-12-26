import { useEffect, useRef, useState } from "react";
import { forCommander, type Credentials } from "./feeds";
import { readStream, reconnect } from "./stream";

const endpoint = "/v1/dashboard/announcements";
const footfallKey = "edda.firstFootfall";
const rateKey = "edda.voiceRate";
const ledgerKey = "edda.voiceSpoken";
const maxSpoken = 512;
const maxQueue = 64;
const now = () => Math.floor(Date.now() / 1000);

function read(key: string) {
	try { return localStorage.getItem(key); } catch { return null; }
}
function write(key: string, value: string) {
	try { localStorage.setItem(key, value); } catch { /* Memory-only when storage is unavailable. */ }
}
function claimSpoken(id: string, at: number) {
	let rows;
	try { rows = JSON.parse(read(ledgerKey) ?? "null"); } catch { rows = null; }
	rows = Array.isArray(rows) ? rows.slice(-maxSpoken) : [];
	if (rows.some(row => Array.isArray(row) && row[0] === id)) return false;
	rows.push([id, at]);
	write(ledgerKey, JSON.stringify(rows.slice(-maxSpoken)));
	return true;
}

// The injected backend runs one utterance and reports completion or error.
// No DOM, transport or browser storage is needed to exercise the player.
type Command = { type: "ready" | "speak" | "retract"; id: string; text: string; expires_at: number; priority: number };
type Item = { text: string; id?: string; expires_at?: number; priority?: number; test?: boolean; started?: boolean; timeout?: ReturnType<typeof setTimeout> };
type Backend = { speak: (text: string, rate: number, done: () => void) => void; cancel: () => void };

export function createPlayer(backend: Backend, { clock = now, claim = claimSpoken,
	lock = (task: () => void) => navigator.locks ? navigator.locks.request(ledgerKey, task) : task(),
	rate }: { clock?: () => number; claim?: typeof claimSpoken; lock?: (task: () => void) => void | Promise<void>; rate: () => number }) {
	const queue: Item[] = [];
	const attempted = new Map<string, number>();
	let active: Item | null = null;

	function finish(item: Item) {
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
	function play(item: Item) {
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
			const item = queue.shift()!;
			if (item.test) {
				active = item;
				try { play(item); } catch { finish(item); }
				continue;
			}
			if ((item.expires_at ?? 0) < clock() || attempted.has(item.id!)) continue;
			active = item;
			const start = () => {
				if (active !== item) return;
				if ((item.expires_at ?? 0) < clock() || !claim(item.id!, clock())) return finish(item);
				attempted.set(item.id!, clock());
				if (attempted.size > maxSpoken) attempted.delete(attempted.keys().next().value!);
				play(item);
			};
			try {
				Promise.resolve(lock(start)).catch(() => finish(item));
			} catch { finish(item); }
		}
	}
	return {
		handleCommand(cmd: Command) {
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


function readSocket(signal: AbortSignal, options: string, onMessage: (message: Command) => void) {
	return new Promise<void>((resolve, reject) => {
		const url = new URL(endpoint + "/ws" + options, location.href);
		url.protocol = location.protocol === "https:" ? "wss:" : "ws:";
		const socket = new WebSocket(url);
		const close = () => { socket.close(); resolve(); };
		signal.addEventListener("abort", close, { once: true });
		socket.onmessage = event => {
			if (signal.aborted || typeof event.data !== "string") return;
			try { onMessage(JSON.parse(event.data)); }
			catch { socket.close(); }
		};
		socket.onclose = () => {
			signal.removeEventListener("abort", close);
			reject(new Error("Voice stream closed"));
		};
	});
}

export function normalizeRate(value: string | null) {
	const rate = Number(value);
	return Number.isFinite(rate) && rate >= 0.5 && rate <= 2 ? rate : 1;
}

export function useVoice({ token, commander, revision, onRefused }: Credentials) {
	const supported = typeof window.speechSynthesis !== "undefined" && typeof SpeechSynthesisUtterance === "function";
	const [enabled, enable] = useState(false);
	const [footfall, updateFootfall] = useState(() => read(footfallKey) !== "off");
	const [rate, updateRate] = useState(() => normalizeRate(read(rateKey)));
	const rateRef = useRef(rate);
	const [status, setStatus] = useState("");
	const [player] = useState(() => createPlayer({
		speak(text, speed, done) {
			const utterance = new SpeechSynthesisUtterance(text);
			utterance.rate = speed;
			utterance.onend = done;
			utterance.onerror = event => {
				if (event.error !== "interrupted" && event.error !== "canceled") setStatus("Speech unavailable. Try Test voice.");
				done();
			};
			window.speechSynthesis.speak(utterance);
		},
		cancel() { window.speechSynthesis.cancel(); },
	}, { rate: () => rateRef.current }));

	useEffect(() => () => player.clear(), [player]);
	useEffect(() => {
		if (!enabled || !supported) return;
		const controller = new AbortController();
		const { signal } = controller;
		setStatus("Connecting voice");
		void reconnect(signal, ready => {
			const onMessage = (message: Command) => {
				if (message.type === "ready") {
					ready();
					setStatus("Voice connected");
				} else player.handleCommand(message);
			};
			const options = forCommander(footfall ? "" : "?no_footfall=true", commander);
			return token ? readStream(endpoint + options, signal, token, onMessage, "announcement") : readSocket(signal, options, onMessage);
		}, seconds => {
			player.clear();
			setStatus(`Reconnecting voice in ${seconds}s`);
		}, onRefused);
		return () => { controller.abort(); player.clear(); };
	}, [enabled, footfall, supported, token, commander, revision, player, onRefused]);

	return {
		supported, enabled, rate, status, footfall,
		setFootfall(value: boolean) {
			updateFootfall(value);
			write(footfallKey, value ? "on" : "off");
		},
		setEnabled(value: boolean) {
			if (value) window.speechSynthesis.resume();
			else setStatus("");
			enable(value);
		},
		setRate(value: string) {
			rateRef.current = normalizeRate(value);
			updateRate(rateRef.current);
			write(rateKey, String(rateRef.current));
		},
		test() {
			window.speechSynthesis.resume();
			player.testVoice();
		},
	};
}

export function VoiceControls({ voice }: { voice: ReturnType<typeof useVoice> }) {
	return <div className="controls">
		<label><input type="checkbox" checked={voice.enabled} disabled={!voice.supported}
			onChange={event => voice.setEnabled(event.target.checked)} /> Voice announcements</label>
		<label><input type="checkbox" checked={voice.footfall} disabled={!voice.supported}
			onChange={event => voice.setFootfall(event.target.checked)} /> First-footfall alerts</label>
		<label>Speech rate <input type="range" min="0.5" max="2" step="0.1" value={voice.rate} disabled={!voice.supported}
			onChange={event => voice.setRate(event.target.value)} /> {voice.rate}×</label>
		<button disabled={!voice.supported} onClick={voice.test}>Test voice</button>
		<span role="status">{voice.supported ? voice.status || (voice.enabled ? "" : "Voice off") : "Speech unavailable in this browser"}</span>
	</div>;
}
