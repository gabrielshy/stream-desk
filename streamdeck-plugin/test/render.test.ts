import { describe, expect, it } from "vitest";

import { breakSpec, onAirScene, sceneSpec, type KeySpec } from "../src/keys.js";
import type { Health, View } from "../src/link.js";
import { SCENES, type DeckState } from "../src/protocol.js";
import { C, esc, fmtClock, MONO, renderKey, textWidth, toDataUrl } from "../src/render.js";

const base: DeckState = {
	t: "state",
	v: 1,
	scene: "live",
	onAir: "live",
	auto: false,
	autoPaused: false,
	graphics: true,
	panic: "off",
	armedMs: 0,
	breakLeft: null,
	timerLeft: null,
	timerScene: false,
	replay: false,
	links: { liftingcast: "ok", obs: "ok", stream: "ok" },
};

function view(over: Partial<DeckState> = {}, health: Health = "live", ageMs = 0): View {
	return { health, state: { ...base, ...over }, ageMs };
}

/** The visible text of an SVG, one entry per <text>. */
function texts(svg: string): string[] {
	return [...svg.matchAll(/<text[^>]*>([^<]*)<\/text>/g)].map((m) => m[1]);
}

const scene = (id: string): KeySpec => sceneSpec({ scene: id });
const all = (svg: string) => texts(svg).join("|");

describe("fmtClock", () => {
	it("formats mm:ss with padding", () => {
		expect(fmtClock(0)).toBe("00:00");
		expect(fmtClock(5)).toBe("00:05");
		expect(fmtClock(95)).toBe("01:35");
		expect(fmtClock(600)).toBe("10:00");
		expect(fmtClock(3600)).toBe("60:00");
		expect(fmtClock(-3)).toBe("00:00");
		expect(fmtClock(59.9)).toBe("00:59");
	});
});

describe("every key is a valid, small SVG", () => {
	const specs: KeySpec[] = [
		...SCENES.map((s) => scene(s.id)),
		{ kind: "scene", scene: null },
		{ kind: "auto" },
		{ kind: "replay" },
		{ kind: "graphics" },
		breakSpec({ minutes: 10 }),
		{ kind: "panic" },
	];
	for (const spec of specs) {
		for (const h of ["live", "offline", "nodata"] as Health[]) {
			it(`${spec.kind} ${"scene" in spec ? String(spec.scene) : ""} ${h}`, () => {
				const svg = renderKey(spec, view({}, h));
				expect(svg.startsWith('<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144"')).toBe(true);
				expect(svg.endsWith("</svg>")).toBe(true);
				// label lines: at most two big lines plus at most one small tag or mark
				const t = texts(svg);
				expect(t.length).toBeGreaterThan(0);
				expect(t.length).toBeLessThanOrEqual(3);
				expect(svg).not.toMatch(/[\u{1F300}-\u{1FAFF}☀-➿]/u);
			});
		}
	}

	it("encodes for setImage as an svg data URL", () => {
		const url = toDataUrl(renderKey({ kind: "auto" }, view()));
		expect(url.startsWith("data:image/svg+xml,")).toBe(true);
		expect(decodeURIComponent(url.slice("data:image/svg+xml,".length))).toContain("<svg");
	});

	it("escapes markup", () => {
		expect(esc(`<a & "b">`)).toBe("&lt;a &amp; &quot;b&quot;&gt;");
	});
});

describe("scene keys", () => {
	it("uses the app's labels, split on at most two lines", () => {
		expect(texts(renderKey(scene("live-board"), view()))).toEqual(["Leaderboard"]);
		expect(texts(renderKey(scene("coming-up"), view()))).toEqual(["Coming", "up"]);
		expect(texts(renderKey(scene("flight"), view()))).toEqual(["Flight", "intro"]);
		expect(texts(renderKey(scene("starting"), view()))).toEqual(["Starting", "soon"]);
	});
	it("the scene on air is a solid red field with an On air line; the others are quiet", () => {
		const on = renderKey(scene("live"), view({ scene: "live" }));
		expect(on).toContain(`fill="${C.red}"`);
		expect(texts(on)).toEqual(["Live", "On air"]);
		const off = renderKey(scene("results"), view({ scene: "live" }));
		expect(off).not.toContain(C.red);
		expect(off).toContain(`fill="${C.field}"`);
		expect(all(off)).not.toContain("On air");
	});
	it("while a replay plays the Replay scene is on air, not the desk scene", () => {
		const v = view({ scene: "live", onAir: "replay", replay: true });
		expect(all(renderKey(scene("replay"), v))).toContain("On air");
		expect(all(renderKey(scene("live"), v))).not.toContain("On air");
	});
	it("while Panic holds the slate no scene is on air", () => {
		const v = view({ scene: "live", onAir: "safe", panic: "on" });
		for (const s of SCENES) expect(all(renderKey(scene(s.id), v))).not.toContain("On air");
	});
	it("an unassigned scene key says so", () => {
		expect(texts(renderKey({ kind: "scene", scene: null }, view()))).toEqual(["Scene", "Not set"]);
	});
});

describe("Auto", () => {
	it("has a green frame with On when on", () => {
		const s = renderKey({ kind: "auto" }, view({ auto: true }));
		expect(s).toContain(`stroke="${C.green}"`);
		expect(texts(s)).toEqual(["Auto", "On"]);
	});
	it("is plain with Off when off", () => {
		const s = renderKey({ kind: "auto" }, view({ auto: false }));
		expect(s).not.toContain(C.green);
		expect(texts(s)).toEqual(["Auto", "Off"]);
	});
	it("shows Paused in amber when paused", () => {
		const s = renderKey({ kind: "auto" }, view({ auto: true, autoPaused: true }));
		expect(texts(s)).toEqual(["Auto", "Paused"]);
		expect(s).toContain(`stroke="${C.amber}"`);
		expect(s).not.toContain(C.green);
	});
});

describe("Replay and Hide graphics", () => {
	it("Replay is lit while a replay plays", () => {
		const lit = renderKey({ kind: "replay" }, view({ replay: true, onAir: "replay" }));
		expect(lit).toContain(`fill="${C.red}"`);
		expect(texts(lit)).toEqual(["Replay", "Playing"]);
		const idle = renderKey({ kind: "replay" }, view());
		expect(idle).not.toContain(C.red);
		expect(texts(idle)).toEqual(["Replay"]);
	});
	it("Hide graphics has an amber frame with Hidden when graphics are off", () => {
		const hidden = renderKey({ kind: "graphics" }, view({ graphics: false }));
		expect(hidden).toContain(`stroke="${C.amber}"`);
		expect(texts(hidden)).toEqual(["Hide", "graphics", "Hidden"]);
		const shown = renderKey({ kind: "graphics" }, view({ graphics: true }));
		expect(shown).not.toContain(C.amber);
		expect(texts(shown)).toEqual(["Hide", "graphics"]);
	});
});

describe("Break", () => {
	it("idle shows its length", () => {
		expect(texts(renderKey(breakSpec({ minutes: 10 }), view()))).toEqual(["Break", "10 min"]);
		expect(texts(renderKey(breakSpec({ minutes: 15 }), view()))).toEqual(["Break", "15 min"]);
		expect(texts(renderKey(breakSpec({}), view()))).toEqual(["Break", "5 min"]);
		expect(texts(renderKey(breakSpec({ minutes: 7 }), view()))).toEqual(["Break", "5 min"]);
		expect(texts(renderKey(breakSpec({ minutes: 0 }), view()))).toEqual(["Break", "No timer"]);
		expect(texts(renderKey(breakSpec({ minutes: "0" }), view({}, "offline")))).toEqual(["Break", "No timer", "Offline"]);
	});
	it("a running break shows mm:ss on every Break key, whatever its length", () => {
		for (const m of [0, 5, 10, 15]) {
			const s = renderKey(breakSpec({ minutes: m }), view({ scene: "break", breakLeft: 95, timerLeft: 95, timerScene: true }));
			expect(texts(s)).toEqual(["01:35", "End break"]);
			expect(s).toContain(`stroke="${C.text}"`);
			expect(s).not.toContain(C.amber);
		}
	});
	it("a break with no timer shows On break and End break", () => {
		for (const m of [0, 5, 10, 15]) {
			const s = renderKey(breakSpec({ minutes: m }), view({ scene: "break", timerScene: true }));
			expect(texts(s)).toEqual(["On break", "End break"]);
			expect(s).toContain(`stroke="${C.text}"`);
			expect(s).not.toContain(C.amber);
		}
	});
	it("a timer on another scene, or the Panic slate, leaves Break keys idle", () => {
		expect(texts(renderKey(breakSpec({ minutes: 10 }), view({ scene: "starting", timerLeft: 300, timerScene: true })))).toEqual(["Break", "10 min"]);
		expect(texts(renderKey(breakSpec({ minutes: 10 }), view({ scene: "break", onAir: "safe", panic: "on" })))).toEqual(["Break", "10 min"]);
	});
	it("ticks down locally between messages and stops at zero", () => {
		const on = (left: number) => ({ scene: "break" as const, breakLeft: left, timerLeft: left, timerScene: true });
		expect(texts(renderKey(breakSpec({ minutes: 5 }), view(on(95), "live", 3000)))[0]).toBe("01:32");
		expect(texts(renderKey(breakSpec({ minutes: 5 }), view(on(95), "live", 3999)))[0]).toBe("01:32");
		expect(texts(renderKey(breakSpec({ minutes: 5 }), view(on(95), "live", 4000)))[0]).toBe("01:31");
		expect(texts(renderKey(breakSpec({ minutes: 5 }), view(on(2), "live", 60000)))[0]).toBe("00:00");
	});
});

describe("Panic", () => {
	it("idle is a red outline, not a red field, and says Press twice", () => {
		const s = renderKey({ kind: "panic" }, view());
		expect(s).toContain(`stroke="${C.redHi}"`);
		expect(s).not.toContain(`fill="${C.red}"`);
		expect(texts(s)).toEqual(["Panic", "Press twice"]);
	});
	it("armed says Press again with the remaining time, counting down locally", () => {
		const s = renderKey({ kind: "panic" }, view({ panic: "armed", armedMs: 3000 }));
		expect(texts(s)).toEqual(["Press", "again", "3 s"]);
		expect(texts(renderKey({ kind: "panic" }, view({ panic: "armed", armedMs: 3000 }, "live", 1200)))[2]).toBe("2 s");
		expect(texts(renderKey({ kind: "panic" }, view({ panic: "armed", armedMs: 1200 }, "live", 100)))[2]).toBe("2 s");
		expect(texts(renderKey({ kind: "panic" }, view({ panic: "armed", armedMs: 1200 }, "live", 5000)))[2]).toBe("0 s");
	});
	it("armed and slate are red fields with a white frame, so they never look like a scene on air (no frame)", () => {
		const frame = `stroke="${C.text}" stroke-width="6"`;
		for (const over of [{ panic: "armed" as const, armedMs: 3000 }, { panic: "on" as const, onAir: "safe" as const }]) {
			const s = renderKey({ kind: "panic" }, view(over));
			expect(s).toContain(`fill="${C.red}"`);
			expect(s).toContain(frame);
		}
		const onAir = renderKey(scene("live"), view({ scene: "live" }));
		expect(onAir).toContain(`fill="${C.red}"`);
		expect(onAir).not.toContain("stroke-width=\"6\"");
	});
	it("on and confirming say Slate on air", () => {
		for (const p of ["on", "confirming"] as const) {
			const s = renderKey({ kind: "panic" }, view({ panic: p, onAir: "safe" }));
			expect(texts(s)).toEqual(["Slate", "on air"]);
		}
	});
});

describe("offline and no data", () => {
	it("dims the key and marks it Offline", () => {
		const s = renderKey({ kind: "auto" }, view({ auto: true }, "offline"));
		expect(s).toContain('opacity="0.35"');
		expect(texts(s)).toEqual(["Auto", "Offline"]);
		expect(s).not.toContain(C.green); // no stale "On" look
	});
	it("marks a stale link No data and hides the old state", () => {
		const s = renderKey(scene("live"), view({ scene: "live" }, "nodata"));
		expect(texts(s)).toEqual(["Live", "No data"]);
		expect(s).not.toContain(C.red);
	});
	it("Panic is dimmed too, so an old armed state cannot look live", () => {
		const s = renderKey({ kind: "panic" }, view({ panic: "armed", armedMs: 3000 }, "nodata"));
		expect(texts(s)).toEqual(["Panic", "No data"]);
	});
	it("renders with no state at all", () => {
		const s = renderKey({ kind: "replay" }, { health: "offline", state: null, ageMs: 0 });
		expect(texts(s)).toEqual(["Replay", "Offline"]);
	});
});

/** Every key kind and every state the renderer can be asked to draw. */
const ALL_SPECS: KeySpec[] = [
	...SCENES.map((s) => scene(s.id)),
	{ kind: "scene", scene: null },
	{ kind: "auto" },
	{ kind: "replay" },
	{ kind: "graphics" },
	...[0, 5, 10, 15].map((m) => breakSpec({ minutes: m })),
	{ kind: "panic" },
];
const ALL_VIEWS: [string, View][] = [
	["idle", view()],
	["other scene on air", view({ scene: "results", onAir: "live" })],
	["auto on", view({ auto: true })],
	["auto paused", view({ auto: true, autoPaused: true })],
	["graphics hidden", view({ graphics: false })],
	["replay playing", view({ onAir: "replay", replay: true })],
	["break with timer", view({ scene: "break", breakLeft: 3599, timerLeft: 3599, timerScene: true })],
	["break no timer", view({ scene: "break", timerScene: true })],
	["panic armed", view({ panic: "armed", armedMs: 3000 })],
	["panic on", view({ panic: "on", onAir: "safe" })],
	["panic confirming", view({ panic: "confirming", onAir: "safe" })],
	["offline", view({ auto: true, replay: true }, "offline")],
	["no data", view({ panic: "armed", armedMs: 3000 }, "nodata")],
	["offline, no state", { health: "offline", state: null, ageMs: 0 }],
	["live, no state yet", { health: "live", state: null, ageMs: 0 }],
];

/** The SVG with each glyph group (drawn on its own 20 grid) cut out, by balanced <g> scanning. */
function withoutGlyphs(svg: string): string {
	let out = svg;
	for (;;) {
		const start = out.indexOf("<g transform");
		if (start < 0) return out;
		const re = /<g[\s>]|<\/g>/g;
		re.lastIndex = start;
		let depth = 0;
		let end = -1;
		for (let m = re.exec(out); m; m = re.exec(out)) {
			depth += m[0] === "</g>" ? -1 : 1;
			if (depth === 0) {
				end = m.index + 4;
				break;
			}
		}
		if (end < 0) return out;
		out = out.slice(0, start) + out.slice(end);
	}
}

function unesc(s: string): string {
	return s.replace(/&lt;/g, "<").replace(/&gt;/g, ">").replace(/&quot;/g, '"').replace(/&amp;/g, "&");
}

describe("the colour rule holds in every state", () => {
	for (const spec of ALL_SPECS) {
		for (const [name, v] of ALL_VIEWS) {
			it(`${spec.kind} ${"scene" in spec ? String(spec.scene) : ""}${"minutes" in spec ? String(spec.minutes) : ""} / ${name}`, () => {
				const svg = renderKey(spec, v);
				const s = v.health === "live" ? v.state : null;
				const onAir = Boolean(s && ((spec.kind === "scene" && spec.scene !== null && onAirScene(s) === spec.scene) || (spec.kind === "replay" && s.replay)));
				const redOk = spec.kind === "panic" || onAir;
				const greenOk = Boolean(s && spec.kind === "auto" && s.auto && !s.autoPaused);
				const amberOk = v.health === "offline" || Boolean(s && ((spec.kind === "auto" && s.autoPaused) || (spec.kind === "graphics" && !s.graphics)));
				if (!redOk) {
					expect(svg).not.toContain(C.red);
					expect(svg).not.toContain(C.redHi);
				}
				if (!greenOk) expect(svg).not.toContain(C.green);
				if (!amberOk) expect(svg).not.toContain(C.amber);
				// Nothing but the palette (plus black-free flat fields): no stray colours, no gradients.
				for (const hex of svg.match(/#[0-9A-Fa-f]{6}/g) ?? []) expect(Object.values(C)).toContain(hex);
				expect(svg).not.toMatch(/Gradient|filter|rx=/);
			});
		}
	}
});

describe("every state is well-formed and fits the key", () => {
	for (const spec of ALL_SPECS) {
		for (const [name, v] of ALL_VIEWS) {
			it(`${spec.kind} ${"scene" in spec ? String(spec.scene) : ""}${"minutes" in spec ? String(spec.minutes) : ""} / ${name}`, () => {
				const svg = renderKey(spec, v);
				expect(svg.startsWith('<svg xmlns="http://www.w3.org/2000/svg" width="144" height="144" viewBox="0 0 144 144">')).toBe(true);
				// Tags balance.
				const stack: string[] = [];
				for (const m of svg.matchAll(/<(\/?)([a-zA-Z]+)[^>]*?(\/?)>/g)) {
					if (m[3]) continue;
					if (m[1]) expect(stack.pop()).toBe(m[2]);
					else stack.push(m[2]);
				}
				expect(stack).toEqual([]);
				// Top-level shapes stay inside the 144 x 144 box (glyphs are drawn on a 20 grid inside a transform).
				const outer = withoutGlyphs(svg);
				expect(outer).not.toContain("transform");
				for (const m of outer.matchAll(/\s(x|y|cx|cy|width|height)="(-?[\d.]+)"/g)) {
					const n = Number(m[2]);
					expect(n).toBeGreaterThanOrEqual(0);
					expect(n).toBeLessThanOrEqual(144);
				}
				// No text wider than the key inside the 6 px frame, by the renderer's width estimate.
				const TEXT = /<text x="([\d.]+)" y="([\d.]+)" text-anchor="(\w+)" font-family="([^"]+)" font-size="([\d.]+)"[^>]*>([^<]*)<\/text>/g;
				expect([...svg.matchAll(TEXT)].length).toBe(texts(svg).length);
				for (const m of svg.matchAll(TEXT)) {
					const x = Number(m[1]);
					const size = Number(m[5]);
					const w = textWidth(unesc(m[6]), size, m[4] === MONO);
					const left = m[3] === "middle" ? x - w / 2 : x;
					expect(left, `${m[6]} at ${size}px`).toBeGreaterThanOrEqual(6);
					expect(left + w, `${m[6]} at ${size}px`).toBeLessThanOrEqual(138);
					expect(size).toBeGreaterThanOrEqual(16);
				}
			});
		}
	}
});
