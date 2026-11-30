// Builds the plugin's PNG images from the run-time renderer (src/render.ts), so the static manifest images
// are exactly what the plugin draws, in the same system fonts. Rasterises SVG with headless Edge.
//
//   node icons-src/build-icons.mjs                  writes com.streamdesk.deck.sdPlugin/imgs/**
//   node icons-src/build-icons.mjs --sheets <dir>   also writes contact sheets rendered from render.ts
//
// Needs Microsoft Edge (set EDGE if it is not in the default place) and the project's devDependencies
// (TypeScript compiles src/ to a temporary folder). Nothing is installed.

import { execFile, execFileSync } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, "..");
const imgs = join(root, "com.streamdesk.deck.sdPlugin", "imgs");
const EDGE = process.env.EDGE ?? "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe";
if (!existsSync(EDGE)) throw new Error(`Edge not found at ${EDGE} (set EDGE)`);

const work = mkdtempSync(join(tmpdir(), "sd-icons-"));

// ---- Compile the renderer ----
const out = join(work, "js");
execFileSync(
	process.execPath,
	[
		join(root, "node_modules", "typescript", "bin", "tsc"),
		...["render.ts", "keys.ts", "protocol.ts"].map((f) => join(root, "src", f)),
		"--outDir", out, "--module", "esnext", "--moduleResolution", "bundler", "--target", "es2023", "--skipLibCheck", "--types", "node",
	],
	{ stdio: "inherit" },
);
writeFileSync(join(out, "package.json"), `{"type":"module"}`);
const { renderKey, GLYPHS, C } = await import(pathToFileURL(join(out, "render.js")).href);
const { breakSpec } = await import(pathToFileURL(join(out, "keys.js")).href);

// ---- Rasterising ----
function page(body, bg = "transparent") {
	return `<!doctype html><html><head><meta charset="utf-8"><style>html,body{margin:0;padding:0;background:${bg};overflow:hidden}svg,img{display:block}</style></head><body>${body}</body></html>`;
}
const sized = (svg, px) => svg.replace(/width="\d+" height="\d+"/, `width="${px}" height="${px}"`);

let n = 0;
function shoot(html, file, w, h) {
	const id = n++;
	const src = join(work, `p${id}.html`);
	writeFileSync(src, html);
	mkdirSync(dirname(file), { recursive: true });
	const args = [
		"--headless=new", "--disable-gpu", "--no-first-run", "--hide-scrollbars", "--force-device-scale-factor=1",
		"--default-background-color=00000000", "--virtual-time-budget=2000",
		`--user-data-dir=${join(work, `u${id}`)}`, `--window-size=${w},${h}`, `--screenshot=${file}`, pathToFileURL(src).href,
	];
	return new Promise((ok, fail) =>
		execFile(EDGE, args, { timeout: 60000 }, (err) => (err && !existsSync(file) ? fail(new Error(`Edge failed for ${file}: ${err.message}`)) : ok(file))),
	);
}
async function all(jobs, limit = 6) {
	const q = [...jobs];
	await Promise.all(Array.from({ length: limit }, async () => { while (q.length) await q.shift()(); }));
}

// ---- The shipped images ----
// A key before the plugin draws it: the renderer's idle face (live link, no state yet). Break shows its
// default length, 5 min.
const NO_STATE = { health: "live", state: null, ageMs: 0 };
const STATIC = {
	scene: { kind: "scene", scene: null },
	auto: { kind: "auto" },
	replay: { kind: "replay" },
	graphics: { kind: "graphics" },
	break: breakSpec({}),
	panic: { kind: "panic" },
};
/** Monochrome white glyph on transparent (action list, category). */
const icon = (g, px) => `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 20 20" color="#FFFFFF">${g}</svg>`;
// Plugin mark: the program frame with an on-air dot.
const MARK = (dot) =>
	`<g fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="square"><rect x="2" y="3" width="16" height="11"/><path d="M7 17H13"/></g><circle fill="${dot}" cx="10" cy="8.5" r="2.5"/>`;
const pluginIcon = (px) =>
	`<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 256 256"><rect width="256" height="256" fill="${C.field}"/><g transform="translate(48 48) scale(8)" color="${C.text}">${MARK(C.redHi)}</g></svg>`;

const jobs = [];
for (const [name, spec] of Object.entries(STATIC)) {
	const svg = renderKey(spec, NO_STATE);
	jobs.push(() => shoot(page(sized(svg, 72)), join(imgs, "actions", name, "key.png"), 72, 72));
	jobs.push(() => shoot(page(sized(svg, 144)), join(imgs, "actions", name, "key@2x.png"), 144, 144));
	jobs.push(() => shoot(page(icon(GLYPHS[name], 20)), join(imgs, "actions", name, "icon.png"), 20, 20));
	jobs.push(() => shoot(page(icon(GLYPHS[name], 40)), join(imgs, "actions", name, "icon@2x.png"), 40, 40));
}
jobs.push(() => shoot(page(icon(MARK("#FFFFFF"), 28)), join(imgs, "plugin", "category.png"), 28, 28));
jobs.push(() => shoot(page(icon(MARK("#FFFFFF"), 56)), join(imgs, "plugin", "category@2x.png"), 56, 56));
jobs.push(() => shoot(page(pluginIcon(256)), join(imgs, "plugin", "icon.png"), 256, 256));
jobs.push(() => shoot(page(pluginIcon(512)), join(imgs, "plugin", "icon@2x.png"), 512, 512));
await all(jobs);
console.log(`wrote ${jobs.length} images under ${imgs}`);

// ---- Contact sheets, every face drawn by renderKey ----
const at = process.argv.indexOf("--sheets");
if (at > 0) {
	const dir = resolve(process.argv[at + 1] ?? join(root, "..", ".frugal-fable", "deck-icons"));
	mkdirSync(dir, { recursive: true });
	const GAP = 24;
	const base = {
		t: "state", v: 1, scene: "live", onAir: "live", auto: false, autoPaused: false, graphics: true, panic: "off", armedMs: 0,
		breakLeft: null, timerLeft: null, timerScene: false, replay: false, links: { liftingcast: "ok", obs: "ok", stream: "ok" },
	};
	const live = (over = {}, ageMs = 0) => ({ health: "live", state: { ...base, ...over }, ageMs });
	const sc = (id) => ({ kind: "scene", scene: id });
	const cell = (svg) => `<div style="width:144px;height:144px;border-radius:14px;overflow:hidden">${svg}</div>`;
	const empty = `<div style="width:144px;height:144px;border-radius:14px;background:#0B0B0B"></div>`;
	const label = (s) => `<div style="font:12px 'Segoe UI';color:#9A9A9A;margin-top:6px;width:144px">${s}</div>`;
	const head = (s) => `<div style="width:96px;font:600 15px 'Segoe UI';color:#EEE;padding-top:60px">${s}</div>`;

	// 1. The README's default 5 x 3 layout with Live on air and Auto on.
	const v = live({ auto: true });
	const deck = [
		{ kind: "auto" }, { kind: "replay" }, { kind: "graphics" }, null, { kind: "panic" },
		sc("live"), sc("live-board"), sc("coming-up"), sc("flight"), sc("starting"),
		sc("results"), sc("thanks"), breakSpec({ minutes: 5 }), breakSpec({ minutes: 10 }), breakSpec({ minutes: 15 }),
	].map((k) => (k ? cell(renderKey(k, v)) : empty)).join("");
	const sheets = [
		shoot(page(`<div style="display:grid;grid-template-columns:repeat(5,144px);gap:${GAP}px;padding:${GAP}px">${deck}</div>`, "#000"),
			join(dir, "deck-5x3.png"), 5 * 144 + 6 * GAP, 3 * 144 + 4 * GAP),
	];

	// 2. Every state of every action.
	const rows = [
		["scene", [
			["Idle", sc("live"), live({ scene: "results" })],
			["On air", sc("live"), live()],
			["On air, 2 lines", sc("starting"), live({ scene: "starting" })],
			["Longest label", sc("live-board"), live()],
			["Replay scene, replay on air", sc("replay"), live({ onAir: "replay", replay: true })],
			["Not set", sc(null), live()],
		]],
		["auto", [
			["Off", { kind: "auto" }, live()],
			["On", { kind: "auto" }, live({ auto: true })],
			["Paused", { kind: "auto" }, live({ auto: true, autoPaused: true })],
		]],
		["replay", [
			["Idle", { kind: "replay" }, live()],
			["Playing", { kind: "replay" }, live({ onAir: "replay", replay: true })],
		]],
		["graphics", [
			["Shown", { kind: "graphics" }, live()],
			["Hidden", { kind: "graphics" }, live({ graphics: false })],
		]],
		["break", [
			["Idle, 10 min", breakSpec({ minutes: 10 }), live()],
			["Idle, no timer", breakSpec({ minutes: 0 }), live()],
			["Running, timer", breakSpec({ minutes: 5 }), live({ scene: "break", breakLeft: 299, timerScene: true })],
			["Running, 60:00", breakSpec({ minutes: 5 }), live({ scene: "break", breakLeft: 3600, timerScene: true })],
			["Running, no timer", breakSpec({ minutes: 5 }), live({ scene: "break", timerScene: true })],
		]],
		["panic", [
			["Idle", { kind: "panic" }, live()],
			["Armed", { kind: "panic" }, live({ panic: "armed", armedMs: 3000 })],
			["Slate on air", { kind: "panic" }, live({ panic: "on", onAir: "safe" })],
			["Confirming", { kind: "panic" }, live({ panic: "confirming", onAir: "safe" })],
		]],
		["unavailable", [
			["Offline, scene", sc("live"), { ...live(), health: "offline" }],
			["No data, Auto on", { kind: "auto" }, { ...live({ auto: true }), health: "nodata" }],
			["Offline, Break", breakSpec({ minutes: 0 }), { ...live(), health: "offline" }],
			["No data, armed Panic", { kind: "panic" }, { ...live({ panic: "armed", armedMs: 3000 }), health: "nodata" }],
			["Offline, Hide graphics", { kind: "graphics" }, { health: "offline", state: null, ageMs: 0 }],
		]],
	];
	const body = rows
		.map(([name, list]) => `<div style="display:flex;gap:${GAP}px;margin-bottom:${GAP - 6}px">${head(name)}` +
			list.map(([c, k, view]) => `<div>${cell(renderKey(k, view))}${label(c)}</div>`).join("") + `</div>`)
		.join("");
	const real = Object.keys(STATIC)
		.map((name) => `<img src="${pathToFileURL(join(imgs, "actions", name, "key.png")).href}" width="72" height="72" style="border-radius:7px">`).join("");
	const icons = Object.keys(STATIC)
		.map((name) => `<img src="${pathToFileURL(join(imgs, "actions", name, "icon.png")).href}" width="20" height="20"><img src="${pathToFileURL(join(imgs, "actions", name, "icon@2x.png")).href}" width="40" height="40">`).join("") +
		`<img src="${pathToFileURL(join(imgs, "plugin", "category.png")).href}" width="28" height="28"><img src="${pathToFileURL(join(imgs, "plugin", "category@2x.png")).href}" width="56" height="56"><img src="${pathToFileURL(join(imgs, "plugin", "icon.png")).href}" width="128" height="128">`;
	const foot =
		`<div style="font:600 15px 'Segoe UI';color:#EEE;margin:8px 0">Shipped key images at 72 px (real size)</div><div style="display:flex;gap:16px">${real}</div>` +
		`<div style="font:600 15px 'Segoe UI';color:#EEE;margin:14px 0 8px">Action list 20 / 40, category 28 / 56, plugin icon (256 at 128)</div>` +
		`<div style="display:flex;gap:16px;align-items:center;background:#2D2D2D;padding:12px;width:fit-content">${icons}</div>`;
	sheets.push(shoot(page(`<div style="padding:${GAP}px">${body}${foot}</div>`, "#000"), join(dir, "all-states.png"), 96 + 6 * (144 + GAP) + 2 * GAP, 1760));

	// 3. The 72 px size of every state, as the deck's own LCD shows it.
	const small = rows.flatMap(([, list]) => list.map(([, k, view]) => `<div style="width:72px;height:72px;border-radius:7px;overflow:hidden">${sized(renderKey(k, view), 72)}</div>`)).join("");
	sheets.push(shoot(page(`<div style="display:grid;grid-template-columns:repeat(9,72px);gap:12px;padding:16px">${small}</div>`, "#000"), join(dir, "all-states-72.png"), 9 * 72 + 8 * 12 + 32, 3 * 72 + 2 * 12 + 32));
	await Promise.all(sheets);
	console.log(`wrote contact sheets to ${dir}`);
}

rmSync(work, { recursive: true, force: true });
