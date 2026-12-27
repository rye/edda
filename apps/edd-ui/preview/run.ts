/**
 * Screenshots of every page from made-up data, without a server or a database:
 *
 *   bun run preview [part of a page's name, or the whole name after "="]… [--widths=320,900]
 *
 * Add --check-map-buttons to exercise all six controls after the galaxy-system screenshot.
 * Writes `.preview/<page>-<width>.png` and `.preview/index.html`, which shows them all. It fails if a page
 * logs an error, breaks the content security policy, is wider than the window, has text outside of its box, hides what has the focus, or has
 * things that overlap beside the galaxy map or on the panel about a body. `--serve` instead keeps the
 * pages open on a local port for a browser. Set CHROME to use another Chrome or Chromium.
 */
import { existsSync } from "node:fs";
import { mkdir, mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { bundle, forever } from "../src/bundle";
import { secured } from "../src/http";
import type { State } from "./commander";
import { answer, pages, type Page, type Persona } from "./fixtures";

const asked = process.argv.find(argument => argument.startsWith("--widths="))?.slice("--widths=".length).split(",").map(Number);
const widths = asked ?? [390, 768, 1440];
interface Size { width: number; height: number; name: string }
const sizes: Size[] = widths.map(width => ({ width, height: width < 700 ? 844 : width < 1200 ? 1024 : 900, name: `${width}` }));
/** Small phones, whose browser takes some of the height too. An open menu has to fit there. */
const small: Size[] = asked ? [] : [[320, 568], [375, 667], [390, 664]].map(([width, height]) => ({ width, height, name: `${width}x${height}` }));
const flat: Size[] = asked ? [] : [[720, 450], [844, 390]].map(([width, height]) => ({ width, height, name: `${width}x${height}` }));
const sizesOf = ({ press, low, at, widest = Infinity }: Page) => at && !asked ? at.map(([width, height]) => ({ width, height, name: `${width}x${height}` })) : [...sizes, ...press ? small : [], ...low ? flat : []].filter(({ width }) => width <= widest);
/** Pages that are longer are cut off. */
const longest = 8000;
const parallel = 5;
const out = join(import.meta.dir, "../.preview");
const filters = process.argv.slice(2).filter(argument => !argument.startsWith("--"));
const chosen = pages.filter(({ name }) => !filters.length || filters.some(filter => filter.startsWith("=") ? name === filter.slice(1) : name.includes(filter)));
if (!chosen.length) throw new Error(`No such page. There are: ${pages.map(({ name }) => name).join(", ")}`);

const source = join(import.meta.dir, "../src/next");
const [app, components] = [await bundle(), await bundle(join(import.meta.dir, "components.tsx"))];
const files = new Map([...app.files, ...components.files]);
const html = { "content-type": "text/html; charset=utf-8" };

/** The dashboard for one kind of person, with the headers of the real server. */
const serve = (persona: Persona, commanders: number, state: State, scenario?: Page["scenario"], asked = 0) => Bun.serve({
	hostname: "127.0.0.1", port: 0, idleTimeout: 0,
	fetch(request) {
		const { pathname } = new URL(request.url);
		const file = files.get(pathname);
		if (file) return secured(file.body, 200, { "content-type": file.type }, forever);
		if (pathname === "/components") return secured(components.page, 200, html);
		if (pathname === "/manifest.webmanifest") return secured(Bun.file(join(source, "manifest.json")), 200, { "content-type": "application/manifest+json" });
		if (pathname.startsWith("/dashboard/icons/") && !pathname.includes("..")) return secured(Bun.file(join(import.meta.dir, "../../../edd-ingest-api/src/dashboard", pathname.slice("/dashboard/".length))));
		if (pathname.startsWith("/v1/") || pathname === "/dashboard/session") return answer(request, persona, commanders, state, scenario, pathname.endsWith("/imports") ? asked++ : 0).then(found => found ?? secured(null, 404));
		return secured(app.page, 200, html);
	},
});
const servers = new Map<string, ReturnType<typeof serve>>();
const address = ({ path, as = "admin", commanders = 1, state = "full", scenario }: Page, width?: number) => {
	// The answers of this scenario get worse with time, so each window needs its own.
	const key = `${as} ${commanders} ${state} ${scenario} ${scenario === "stale" ? width : ""}`;
	if (!servers.has(key)) servers.set(key, serve(as, commanders, state, scenario));
	return new URL(path, servers.get(key)!.url).href;
};

if (process.argv.includes("--serve")) {
	for (const page of chosen) console.log(`${page.name.padEnd(24)}${address(page)}`);
	await new Promise(() => {});
}

const chrome = [process.env.CHROME, "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", "/Applications/Chromium.app/Contents/MacOS/Chromium",
	Bun.which("google-chrome"), Bun.which("chromium"), Bun.which("chromium-browser")].find(path => path && existsSync(path));
if (!chrome) throw new Error("Chrome was not found. Set CHROME to its path.");
const profile = await mkdtemp(join(tmpdir(), "edd-preview-"));
// Leave headroom for other work when SwiftShader fans out across cores.
const priority = process.platform === "darwin" ? ["nice", "-n", "10", "taskpolicy", "-c", "utility"] : [];
const browser = Bun.spawn([...priority, chrome, "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run", "--no-default-browser-check",
	"--disable-background-networking", "--disable-component-update", "--disable-sync", "--use-mock-keychain", "--password-store=basic", "--mute-audio",
	"--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--hide-scrollbars", "about:blank"], { stdout: "ignore", stderr: "pipe" });

async function endpoint() {
	const decoder = new TextDecoder();
	let text = "";
	for await (const chunk of browser.stderr) {
		text += decoder.decode(chunk, { stream: true });
		const url = text.match(/ws:\/\/\S+/)?.[0];
		if (url) return url;
	}
	throw new Error(`Chrome did not start: ${text}`);
}

type Params = Record<string, any>;
/** A connection to Chrome's debugger. */
async function connect() {
	const socket = new WebSocket(await endpoint());
	await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
	let last = 0;
	const waiting = new Map<number, { resolve: (value: Params) => void; reject: (error: Error) => void }>();
	const listeners = new Map<string, (method: string, params: Params) => void>();
	socket.onmessage = ({ data }) => {
		const { id, result, error, sessionId, method, params } = JSON.parse(String(data));
		if (id === undefined) return listeners.get(sessionId)?.(method, params);
		const call = waiting.get(id);
		waiting.delete(id);
		if (error) call?.reject(new Error(error.message));
		else call?.resolve(result);
	};
	const send = (method: string, params: Params = {}, sessionId?: string) => new Promise<Params>((resolve, reject) => {
		waiting.set(++last, { resolve, reject });
		socket.send(JSON.stringify({ id: last, method, params, sessionId }));
	});
	return { send, listeners };
}

/** Runs in the page: gives everything the focus in turn, there and back, and names what is then behind something else. */
const coveredFocus = `async () => {
	const names = new Set();
	const all = [...document.querySelectorAll("a[href], button, input, select, textarea, summary, [tabindex='0']")].filter(element => !element.disabled && element.checkVisibility());
	for (const element of [...all, ...all.toReversed()]) {
		if (!element.isConnected) continue;
		element.focus();
		// What opened for the last one, such as the list of the search bar, closes first.
		await Promise.resolve();
		const { left, right, top, bottom } = element.getBoundingClientRect();
		if (document.activeElement !== element || right - left < 4 || bottom - top < 4) continue;
		const seen = [.1, .3, .5, .7, .9].some(x => [.1, .3, .5, .7, .9].some(y => {
			const hit = document.elementFromPoint(left + x * (right - left), top + y * (bottom - top));
			// Marks of one drawing may lie over each other.
			return hit && (element.contains(hit) || hit.contains(element) || element.ownerSVGElement?.contains(hit));
		}));
		if (!seen) names.add(element.tagName.toLowerCase() + " \\"" + (element.getAttribute("aria-label") ?? element.textContent).trim().slice(0, 40) + "\\"");
	}
	document.activeElement?.blur();
	scrollTo(0, 0);
	return [...names];
}`;

/** Runs in the page: names the texts that are wider than the box they are in, and so run into what is next to them. */
const spilledText = `() => {
	const names = new Set();
	const text = document.createTreeWalker(document.querySelector("main") ?? document.body, NodeFilter.SHOW_TEXT);
	for (const range = document.createRange(); text.nextNode();) {
		let box = text.currentNode.parentElement;
		if (!text.currentNode.data.trim() || box.closest("svg, option, select, .visually-hidden, pre") || !box.checkVisibility()) continue;
		while (["inline", "contents"].includes(getComputedStyle(box).display)) box = box.parentElement;
		range.selectNodeContents(text.currentNode);
		const { right } = range.getBoundingClientRect();
		let scrolls = false;
		for (let parent = box; parent; parent = parent.parentElement) scrolls ||= ["auto", "scroll"].includes(getComputedStyle(parent).overflowX) || getComputedStyle(parent).textOverflow === "ellipsis";
		if (right > box.getBoundingClientRect().right + 1 && getComputedStyle(box).overflowX === "visible" || right > innerWidth && !scrolls) names.add(box.tagName.toLowerCase() + " \\"" + box.textContent.trim().slice(0, 40) + "\\"");
	}
	return [...names];
}`;

/** Runs in the page: names what lies over something else beside the galaxy map, a logo that no header holds, and what takes room from a map without its toolbar. */
const mapOverlaps = `async () => {
	// What measures itself, such as the map, can have its old size for a frame.
	for (let frame = 0; frame < 2; frame++) await new Promise(requestAnimationFrame);
	const map = document.querySelector(".explorer:not([data-orrery])"), found = [];
	if (!map) return found;
	const boxes = selector => [...map.querySelectorAll(selector)].filter(element => element.checkVisibility()).map(element => {
		const { left, right, top, bottom } = element.getBoundingClientRect(), panels = element.parentElement.matches(".explorer-panels") && element.parentElement.getBoundingClientRect();
		// A long panel scrolls in its column.
		return { name: selector, left, right, top: panels ? Math.max(top, panels.top) : top, bottom: panels ? Math.min(bottom, panels.bottom) : bottom };
	});
	const compare = groups => groups.forEach((group, index) => groups.slice(index + 1).forEach(others => group.forEach(a => others.forEach(b => {
		const wide = Math.min(a.right, b.right) - Math.max(a.left, b.left), high = Math.min(a.bottom, b.bottom) - Math.max(a.top, b.top);
		if (wide > .5 && high > .5) found.push(a.name + " and " + b.name + " overlap by " + Math.round(wide) + " by " + Math.round(high) + " px");
	}))));
	compare([".explorer-legend", ".explorer-position", ".explorer-caption", ".explorer-panels > *", "[data-map-controls]", ".explorer-notice", ".explorer-loading", ".explorer-toolbar[data-hidden] > * > button"].map(boxes));
	compare([".explorer-legend-title", ".explorer-legend .density-ramp", ".explorer-legend-ends span", ".explorer-legend .explorer-spectrum", ".explorer-legend-keys", ".explorer-legend-help"].map(selector => boxes(selector)));
	const header = document.querySelector("header");
	// Without its links and fields, it is only as high as the logo.
	if (header.offsetHeight < 40 && [...header.children].some(part => part.matches("a") && part.checkVisibility())) found.push("the logo shows without its header");
	if (map.matches("[data-clear]")) {
		if (["header", "header nav", "header nav a"].some(selector => document.querySelector(selector)?.checkVisibility())) found.push("shows the header or its links, which are hidden with the toolbar");
		const { left, top, right, bottom } = map.querySelector(".explorer-stage").getBoundingClientRect();
		if (Math.max(Math.abs(left), Math.abs(top), Math.abs(right - innerWidth), Math.abs(bottom - innerHeight)) > .5) found.push("does not give the map the whole window without the toolbar");
	}
	return found;
}`;

/** Runs in the page: names what lies on the panel about a body of the orrery. */
const coveredFacts = `() => {
	const facts = document.querySelector(".orr-facts")?.getBoundingClientRect();
	return !facts ? [] : [...document.querySelectorAll(".orr-tools button, .orr-title, [data-map-controls]")].filter(element => {
		const { left, right, top, bottom } = element.getBoundingClientRect();
		return element.checkVisibility() && right > facts.left + 1 && left < facts.right - 1 && bottom > facts.top + 1 && top < facts.bottom - 1;
	}).map(element => "covers the panel about a body: " + element.textContent.slice(0, 40));
}`;

/** Runs in the page: whether a finger reaches the last control of the menu that is open, after scrolling to it. */
const coveredChoice = `button => {
	const panel = button.ariaExpanded === "true" && document.getElementById(button.getAttribute("aria-controls"));
	const last = [...panel ? panel.querySelectorAll("button, input") : []].at(-1);
	if (!last) return ["opened no menu"];
	last.scrollIntoView({ block: "nearest" });
	const { left, right, top, bottom } = last.getBoundingClientRect();
	const hit = document.elementFromPoint((left + right) / 2, (top + bottom) / 2);
	panel.scrollTop = 0;
	return hit === last ? [] : ["covers the last choice of its menu: " + (last.textContent || last.type)];
}`;

// Pan off center so zooming moves the selected marker while the buttons stay put.
const stationaryButtons = `async () => {
	const canvas = document.querySelector(".explorer-map");
	const group = () => document.querySelector('[aria-label="Move the map"]');
	const key = key => canvas.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
	const press = label => [...document.querySelectorAll(".explorer-toolbar button")].find(b => b.textContent === label).click();
	key("3");
	await new Promise(requestAnimationFrame);
	if (!group()) {
		press("Options");
		await Promise.resolve();
		press("Map buttons");
		await Promise.resolve();
	}
	const buttons = group()?.querySelectorAll("button");
	if (buttons?.length !== 6 || !document.querySelector('[aria-label="System inspector"]')) return ["missing map buttons or inspector"];
	const start = group().getBoundingClientRect();
	key("ArrowLeft");
	key(innerWidth < 832 ? "ArrowDown" : "ArrowUp");
	for (const button of buttons) {
		for (let i = 1; i <= 30; i++) {
			button.click();
			await Promise.resolve();
			const rect = group().getBoundingClientRect();
			if (rect.x !== start.x || rect.y !== start.y) return ["map buttons moved on " + button.title + " press " + i];
		}
	}
	return [];
}`;

/** Takes one screenshot, and returns what was wrong with the page. */
async function shoot({ send, listeners }: Awaited<ReturnType<typeof connect>>, page: Page, { width, height: visible, name }: Size) {
	const problems: string[] = [];
	// With a storage of its own, so what one page remembers does not change the next.
	const { browserContextId } = await send("Target.createBrowserContext");
	const { targetId } = await send("Target.createTarget", { url: "about:blank", browserContextId, newWindow: true, width, height: visible });
	const { sessionId } = await send("Target.attachToTarget", { targetId, flatten: true });
	const call = (method: string, params?: Params) => send(method, params, sessionId);
	const evaluate = async (expression: string) => (await call("Runtime.evaluate", { expression, returnByValue: true, awaitPromise: true })).result.value;
	listeners.set(sessionId, (method, params) => {
		if (method === "Runtime.exceptionThrown") problems.push(params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
		if (method === "Runtime.consoleAPICalled" && params.type === "error") problems.push(params.args.map((value: Params) => value.value ?? value.description).join(" "));
		// Some feeds are missing on purpose, and a page has to say so itself.
		if (method === "Log.entryAdded" && params.entry.level === "error" && params.entry.source !== "network") problems.push(params.entry.text);
	});
	try {
		await Promise.all(["Page.enable", "Runtime.enable", "Log.enable"].map(method => call(method)));
		await call("Emulation.setDeviceMetricsOverride", { width, height: visible, deviceScaleFactor: 1, mobile: width < 700 });
		await call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-reduced-motion", value: page.share === undefined ? "reduce" : "no-preference" }] });
		// Stops the clock of the orrery, and with it the way from the galaxy map into a system.
		if (page.share !== undefined) await call("Page.addScriptToEvaluateOnNewDocument", { source: `window.orreryHeld = { time: ${Date.now()} };` });
		if (page.before) await call("Page.addScriptToEvaluateOnNewDocument", { source: page.before });
		// Several pages are open at once. Each has to go on as if someone looked at it, or it does not repeat what the server refused.
		await call("Emulation.setFocusEmulationEnabled", { enabled: true });
		await call("Page.navigate", { url: address(page, width) });
		// Until nothing has been drawn for a moment. Some pages count seconds, so not for long.
		await evaluate(`new Promise(done => {
			const started = performance.now();
			let changed = started, size = -1;
			const look = setInterval(() => {
				const now = performance.now(), next = document.getElementById("app")?.innerHTML.length ?? 0;
				if (Math.abs(next - size) > 200 || document.querySelector("main [aria-busy=true], main [role=status][aria-label^=Loading], .orr-loading")) { size = next; changed = now; }
				if (next && now - changed > ${page.quiet ?? (page.path.startsWith("/explorer") ? 2500 : 700)} || now - started > 15_000) { clearInterval(look); done(); }
			}, 50);
		})`);
		if (page.share !== undefined) await evaluate(`window.orreryHeld.show(${page.share}); new Promise(done => setTimeout(done, 400))`);
		if (page.act) {
			const wrong = await evaluate(page.act);
			if (Array.isArray(wrong)) problems.push(...wrong);
			await evaluate("new Promise(done => setTimeout(done, 300))");
		}
		problems.push(...await evaluate(`(${mapOverlaps})()`), ...await evaluate(`(${coveredFacts})()`));
		const press = () => page.press && evaluate(`document.querySelector(${JSON.stringify(page.press)}).click()`);
		await press();
		if (page.press) problems.push(...await evaluate(`(${coveredChoice})(document.querySelector(${JSON.stringify(page.press)}))`));
		const [wide, height] = await evaluate(`[document.documentElement.scrollWidth, document.documentElement.scrollHeight]`);
		if (wide > width) {
			const widest = await evaluate(`[...document.querySelectorAll("main *, header *")].filter(element => element.getBoundingClientRect().right > ${width} + 1
				&& !element.closest("svg")).slice(0, 3).map(element => element.tagName.toLowerCase() + "." + element.className).join(", ")`);
			problems.push(`is ${wide - width} px wider than the window: ${widest}`);
		}
		const spilled = await evaluate(`(${spilledText})()`);
		if (spilled.length) problems.push(`has text outside of its box: ${spilled.join(", ")}`);
		// The window grows to the length of the page, because Chrome does not always draw correctly what is outside of it.
		if (height > visible && !page.fold) {
			await call("Emulation.setDeviceMetricsOverride", { width, height: Math.min(longest, height), deviceScaleFactor: 1, mobile: width < 700 });
			await evaluate("new Promise(done => setTimeout(done, 150))");
		}
		// The first picture after a change of size can still have the old one, and then repeats the page to fill the new one.
		await call("Page.captureScreenshot", { format: "png" });
		const { data } = await call("Page.captureScreenshot", { format: "png" });
		await Bun.write(join(out, `${page.name}-${name}.png`), Buffer.from(data, "base64"));
		await call("Emulation.setDeviceMetricsOverride", { width, height: visible, deviceScaleFactor: 1, mobile: width < 700 });
		if (height > visible) await evaluate("new Promise(done => setTimeout(done, 150))");
		// Maintenance has many of these lines, and each has to work with a finger. Names within an event are a dense list.
		if (page.path.startsWith("/backend")) {
			const low = await evaluate(`[...document.querySelectorAll("main summary")].filter(line => line.checkVisibility() && !line.closest("details details")
				&& line.getBoundingClientRect().height < 40).map(line => line.textContent).join(", ")`);
			if (low) problems.push(`has lines to open that are too low for a finger: ${low}`);
		}
		// An open menu covers the page until the focus leaves it.
		await press();
		// On the way into a system the galaxy map is still behind it for a moment.
		const covered = page.share === undefined ? await evaluate(`(${coveredFocus})()`) : [];
		if (covered.length) problems.push(`hides what has the focus: ${covered.join(", ")}`);
		if (page.name === "galaxy-system" && process.argv.includes("--check-map-buttons")) {
			problems.push(...await evaluate(`(${stationaryButtons})()`));
		}
	} finally {
		listeners.delete(sessionId);
		await send("Target.closeTarget", { targetId });
		await send("Target.disposeBrowserContext", { browserContextId });
	}
	return problems.map(problem => `${page.name} at ${name}: ${problem}`);
}

try {
	await mkdir(out, { recursive: true });
	const debuggerApi = await connect();
	const jobs = chosen.flatMap(page => sizesOf(page).map(size => [page, size] as const));
	const problems: string[] = [], count = jobs.length;
	await Promise.all(Array.from({ length: parallel }, async () => {
		for (let job = jobs.shift(); job; job = jobs.shift()) problems.push(...await shoot(debuggerApi, ...job));
	}));
	await Bun.write(join(out, "index.html"), `<!doctype html><meta charset="utf-8"><title>Preview</title>
<style>body{background:#222;color:#eee;font:16px system-ui;margin:2rem}div{display:flex;gap:1rem;align-items:start}img{border:1px solid #555;max-height:50rem}</style>
${chosen.map(page => `<h2>${page.name}</h2><div>${sizesOf(page).map(({ name }) => `<a href="${page.name}-${name}.png"><img src="${page.name}-${name}.png" alt="${page.name} at ${name}"></a>`).join("")}</div>`).join("\n")}`);
	console.log(`${count} screenshots in ${out}`);
	for (const problem of problems) console.error(problem);
	process.exitCode = problems.length ? 1 : 0;
} finally {
	browser.kill();
	await browser.exited;
	for (const server of servers.values()) await server.stop(true);
	await rm(profile, { recursive: true, force: true });
}
