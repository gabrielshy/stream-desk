import { armedMsLeft, breakRunning, breakSecondsLeft, onAirScene, sceneLabel, type KeySpec } from "./keys.js";
import type { View } from "./link.js";

/**
 * Colours. One rule: red only for on air and Panic, green only for Auto on, amber only for warnings
 * (Auto paused, graphics hidden, no connection). Unavailable is dimmed grey.
 */
export const C = {
	field: "#141414",
	text: "#EEEEEE",
	dim: "#8C8C8C",
	red: "#C8102E",
	redHi: "#E5263C",
	green: "#3DDC84",
	amber: "#F5B83D",
} as const;

/**
 * System fonts only: the Stream Deck software rasterises these SVGs with the fonts installed on the
 * machine, so the app's IBM Plex cannot be relied on.
 */
export const SANS = "'Segoe UI Semibold', 'Segoe UI', sans-serif";
export const MONO = "Consolas, 'Cascadia Mono', monospace";

/** Segoe UI Semibold advance widths in 1/100 em, measured once in Edge; unknown characters count as "M". */
const SEMIBOLD: Record<string, number> = {
	" ": 27, a: 52, b: 60, c: 47, d: 60, e: 53, f: 34, g: 60, h: 58, i: 26, j: 26, k: 52, l: 26, m: 89, n: 58, o: 60,
	p: 60, q: 60, r: 37, s: 43, t: 36, u: 58, v: 51, w: 76, x: 50, y: 51, z: 46, A: 67, B: 60, C: 62, D: 72, E: 52,
	F: 50, G: 70, H: 74, I: 29, J: 40, K: 61, L: 49, M: 92, N: 77, O: 76, P: 58, Q: 76, R: 62, S: 54, T: 55, U: 70,
	V: 64, W: 97, X: 62, Y: 58, Z: 59, "0": 56, "1": 40, "2": 56, "3": 56, "4": 58, "5": 56, "6": 56, "7": 54, "8": 56,
	"9": 56, ":": 24, ".": 24, ",": 24, "'": 26, "-": 40,
};

/** Estimated width in px of `s` at `size` px, without a DOM (Consolas is 0.55 em a character). */
export function textWidth(s: string, size: number, mono = false): number {
	if (mono) return s.length * 0.55 * size;
	let w = 0;
	for (const ch of s) w += SEMIBOLD[ch] ?? 92;
	return (w / 100) * size;
}

/** Widest a line may be: the key less the 6 px frame and a margin. */
export const MAX_TEXT_W = 124;

/** Largest size up to `max` at which every line fits MAX_TEXT_W. */
function fit(lines: string[], max: number, mono = false): number {
	const widest = Math.max(...lines.map((l) => textWidth(l, 100, mono)), 1);
	return Math.min(max, Math.floor((MAX_TEXT_W * 100) / widest));
}

/**
 * Line glyphs on one 20 x 20 grid with a 2-unit stroke (the action-list icons use the same drawings).
 * `currentColor` takes the glyph colour.
 */
const ST = `fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="square" stroke-linejoin="miter"`;
const FI = `fill="currentColor" stroke="none"`;
export const GLYPHS = {
	scene: `<g ${ST}><rect x="2" y="3" width="16" height="10"/><path d="M7 17H13"/></g>`,
	auto:
		`<g ${ST}><path d="M15.5 6.5A6.5 6.5 0 0 0 3.6 8.6" stroke-linecap="butt"/><path d="M4.5 13.5A6.5 6.5 0 0 0 16.4 11.4" stroke-linecap="butt"/></g>` +
		`<path ${FI} d="M17.5 3.5V9.5H11.5Z"/><path ${FI} d="M2.5 16.5V10.5H8.5Z"/>`,
	replay: `<g ${ST}><path d="M4.4 6.5A7 7 0 1 1 3 10.5" stroke-linecap="butt"/></g><path ${FI} d="M2 2.5V8.5H8Z"/><path ${FI} d="M8.5 7V14L14 10.5Z"/>`,
	graphics: `<g ${ST}><rect x="2" y="3" width="16" height="14"/></g><rect ${FI} x="5" y="11" width="8" height="3"/>`,
	graphicsOff: `<g ${ST}><rect x="2" y="3" width="16" height="14"/><path d="M5 14L15 6"/></g>`,
	break: `<g ${ST}><circle cx="10" cy="11.5" r="6.5"/><path d="M8 2H12M10 2V5M10 11.5V8"/></g>`,
	panic:
		`<g ${ST}><path d="M6.7 2H13.3L18 6.7V13.3L13.3 18H6.7L2 13.3V6.7Z"/><path d="M10 5.5V11" stroke-linecap="butt"/></g>` +
		`<rect ${FI} x="9" y="13" width="2" height="2"/>`,
	panicOn:
		`<path ${FI} d="M6.7 1H13.3L19 6.7V13.3L13.3 19H6.7L1 13.3V6.7Z"/>` +
		`<path fill="none" stroke="${C.red}" stroke-width="2" d="M10 5.5V11"/><rect fill="${C.red}" x="9" y="13" width="2" height="2"/>`,
} as const;
export type GlyphName = keyof typeof GLYPHS;

interface Face {
	/** Label at the bottom, at most two lines. */
	lines: string[];
	glyph?: GlyphName;
	/** A large mono figure in place of the glyph (break countdown). */
	big?: string;
	fill?: string;
	fg?: string;
	glyphColor?: string;
	/** 6 px inset frame. */
	frame?: string;
	/** Status line at the top. */
	tag?: string;
	tagColor?: string;
	/** A dot before the status line (on air). */
	dot?: boolean;
	/** Emit the status line before the label (document order only; position is unchanged). */
	tagFirst?: boolean;
}

export function esc(s: string): string {
	return s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");
}

/** mm:ss, minutes padded, e.g. 95 -> "01:35". */
export function fmtClock(totalSeconds: number): string {
	const s = Math.max(0, Math.floor(totalSeconds));
	const m = Math.floor(s / 60);
	return `${String(m).padStart(2, "0")}:${String(s % 60).padStart(2, "0")}`;
}

function txt(x: number, y: number, s: string, size: number, color: string, mono = false, anchor = "middle"): string {
	const family = mono ? MONO : SANS;
	const weight = mono ? 400 : 600;
	return `<text x="${x}" y="${y}" text-anchor="${anchor}" font-family="${family}" font-size="${size}" font-weight="${weight}" fill="${color}">${esc(s)}</text>`;
}

/** The status line at the top, optionally with a dot. */
function tagLine(s: string, color: string, dot: boolean): string {
	const size = fit([s], 20);
	if (!dot) return txt(72, 26, s, size, color);
	const w = textWidth(s, size);
	const x0 = Math.round(72 - (w + 16) / 2);
	return `<circle cx="${x0 + 5}" cy="20" r="5" fill="${color}"/>` + txt(x0 + 16, 26, s, size, color, false, "start");
}

function labelBlock(lines: string[], color: string): string {
	if (lines.length === 1) return txt(72, 116, lines[0], fit(lines, 26), color);
	const size = fit(lines, 22);
	return txt(72, 105, lines[0], size, color) + txt(72, 128, lines[1], size, color);
}

const GLYPH_PX = 44;
const GLYPH_Y = 34;

/** Everything on the key except the field: frame, glyph or figure, label, status line. */
function body(f: Face): string {
	const fg = f.fg ?? C.text;
	let s = "";
	if (f.frame) s += `<rect x="3" y="3" width="138" height="138" fill="none" stroke="${f.frame}" stroke-width="6"/>`;
	if (f.big) s += txt(72, 72, f.big, fit([f.big], 36, true), fg, true);
	else if (f.glyph) {
		s += `<g transform="translate(${72 - GLYPH_PX / 2} ${GLYPH_Y}) scale(${GLYPH_PX / 20})" color="${f.glyphColor ?? fg}">${GLYPHS[f.glyph]}</g>`;
	}
	const tag = f.tag ? tagLine(f.tag, f.tagColor ?? fg, Boolean(f.dot)) : "";
	if (f.tagFirst) s += tag;
	s += labelBlock(f.lines, fg);
	if (!f.tagFirst) s += tag;
	return s;
}

const OPEN = `<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144">`;

function draw(f: Face): string {
	return `${OPEN}<rect width="144" height="144" fill="${f.fill ?? C.field}"/>${body(f)}</svg>`;
}

/** The idle face dimmed, its own status folded into the label, the reason on the status line. */
function drawDimmed(f: Face, reason: string, warn: boolean): string {
	const lines = f.tag && f.lines.length === 1 ? [f.lines[0], f.tag] : f.lines;
	const quiet: Face = { ...f, lines, tag: undefined, dot: false, fill: undefined };
	return (
		`${OPEN}<rect width="144" height="144" fill="${C.field}"/>` +
		`<g opacity="0.35">${body(quiet)}</g>` +
		tagLine(reason, warn ? C.amber : C.dim, false) +
		`</svg>`
	);
}

const SPLIT: Record<string, string[]> = {
	"Coming up": ["Coming", "up"],
	"Flight intro": ["Flight", "intro"],
	"Starting soon": ["Starting", "soon"],
};

/** The key as it looks with no usable data. */
function idleFace(spec: KeySpec): Face {
	switch (spec.kind) {
		case "scene":
			return { glyph: "scene", lines: spec.scene ? (SPLIT[sceneLabel(spec.scene)] ?? [sceneLabel(spec.scene)]) : ["Scene"] };
		case "auto":
			return { glyph: "auto", lines: ["Auto"] };
		case "replay":
			return { glyph: "replay", lines: ["Replay"] };
		case "graphics":
			return { glyph: "graphics", lines: ["Hide", "graphics"] };
		case "break":
			return { glyph: "break", lines: ["Break"], tag: spec.minutes === 0 ? "No timer" : `${spec.minutes} min`, tagColor: C.dim };
		case "panic":
			return { glyph: "panic", glyphColor: C.redHi, frame: C.redHi, lines: ["Panic"] };
	}
}

function liveFace(spec: KeySpec, v: View): Face {
	const s = v.state;
	if (!s) return idleFace(spec);
	switch (spec.kind) {
		case "scene": {
			if (!spec.scene) return { glyph: "scene", glyphColor: C.dim, lines: ["Scene"], tag: "Not set", tagColor: C.dim };
			const f = idleFace(spec);
			if (onAirScene(s) === spec.scene) return { ...f, fill: C.red, tag: "On air", dot: true };
			return f;
		}
		case "auto": {
			if (s.autoPaused) return { glyph: "auto", glyphColor: C.amber, frame: C.amber, lines: ["Auto"], tag: "Paused", tagColor: C.amber };
			if (s.auto) return { glyph: "auto", glyphColor: C.green, frame: C.green, lines: ["Auto"], tag: "On", tagColor: C.green };
			return { glyph: "auto", glyphColor: C.dim, lines: ["Auto"], tag: "Off", tagColor: C.dim };
		}
		case "replay":
			if (s.replay) return { glyph: "replay", fill: C.red, lines: ["Replay"], tag: "Playing", dot: true };
			return idleFace(spec);
		case "graphics":
			if (!s.graphics) {
				return { glyph: "graphicsOff", glyphColor: C.amber, frame: C.amber, lines: ["Hide", "graphics"], tag: "Hidden", tagColor: C.amber };
			}
			return idleFace(spec);
		case "break": {
			if (!breakRunning(s)) return idleFace(spec);
			const left = breakSecondsLeft(s, v.ageMs);
			if (left === null) return { glyph: "break", frame: C.text, lines: ["End break"], tag: "On break", tagColor: C.dim, tagFirst: true };
			return { big: fmtClock(left), frame: C.text, lines: ["End break"] };
		}
		case "panic": {
			if (s.panic === "on" || s.panic === "confirming") {
				return { glyph: "panicOn", fill: C.red, frame: C.text, lines: ["Slate", "on air"] };
			}
			if (s.panic === "armed") {
				const secs = Math.ceil(armedMsLeft(s, v.ageMs) / 1000);
				return { glyph: "panic", fill: C.red, frame: C.text, lines: ["Press", "again"], tag: `${secs} s` };
			}
			return { ...idleFace(spec), tag: "Press twice", tagColor: C.dim };
		}
	}
}

/** The SVG for one key in the given link view. */
export function renderKey(spec: KeySpec, v: View): string {
	if (v.health === "live") return draw(liveFace(spec, v));
	return drawDimmed(idleFace(spec), v.health === "offline" ? "Offline" : "No data", v.health === "offline");
}

/** The value `setImage` takes for an SVG string (an encoded data URL). */
export function toDataUrl(svg: string): string {
	return `data:image/svg+xml,${encodeURIComponent(svg)}`;
}
