import { describe, expect, it } from "vitest";

import { Controller, type KeyHandle, type LinkLike } from "../src/controller.js";
import { breakSpec, commandFor, sceneSpec, type KeySpec } from "../src/keys.js";
import type { SendResult, View } from "../src/link.js";
import type { CommandSpec, DeckState } from "../src/protocol.js";
import { SCENES, cmdMessage, parseIncoming } from "../src/protocol.js";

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

describe("command building", () => {
	it("a scene key sends its scene id, for all nine scenes", () => {
		for (const s of SCENES) {
			expect(commandFor(sceneSpec({ scene: s.id }), base)).toEqual({ cmd: "scene", arg: s.id });
		}
	});
	it("an unassigned or invalid scene key sends nothing", () => {
		expect(commandFor(sceneSpec({}), base)).toBeNull();
		expect(commandFor(sceneSpec({ scene: "nope" }), base)).toBeNull();
	});
	it("Auto toggles, Replay and Hide graphics are plain commands", () => {
		expect(commandFor({ kind: "auto" }, base)).toEqual({ cmd: "auto", arg: "toggle" });
		expect(commandFor({ kind: "replay" }, base)).toEqual({ cmd: "replay" });
		expect(commandFor({ kind: "graphics" }, base)).toEqual({ cmd: "graphics" });
	});
	it("Break starts its length when idle (settings may arrive as strings)", () => {
		expect(commandFor(breakSpec({ minutes: "5" }), base)).toEqual({ cmd: "break", arg: 5 });
		expect(commandFor(breakSpec({ minutes: "10" }), base)).toEqual({ cmd: "break", arg: 10 });
		expect(commandFor(breakSpec({ minutes: 15 }), base)).toEqual({ cmd: "break", arg: 15 });
		expect(commandFor(breakSpec({ minutes: "99" }), base)).toEqual({ cmd: "break", arg: 5 });
		expect(commandFor(breakSpec({}), base)).toEqual({ cmd: "break", arg: 5 });
		expect(commandFor(breakSpec({ minutes: "" }), base)).toEqual({ cmd: "break", arg: 5 });
	});
	it("a No timer Break key starts a break with no argument", () => {
		expect(commandFor(breakSpec({ minutes: "0" }), base)).toEqual({ cmd: "break" });
		expect(commandFor(breakSpec({ minutes: 0 }), base)).toEqual({ cmd: "break" });
		expect(JSON.parse(cmdMessage("c4", { cmd: "break" }))).toEqual({ t: "cmd", id: "c4", cmd: "break" });
	});
	it("while a break runs (scene is break, timer or not) every Break key sends breakEnd", () => {
		const timed = { ...base, scene: "break" as const, breakLeft: 120, timerLeft: 120, timerScene: true };
		const untimed = { ...base, scene: "break" as const, timerScene: true };
		for (const s of [timed, untimed, { ...timed, breakLeft: 0 }]) {
			for (const m of [0, 5, 10, 15]) expect(commandFor(breakSpec({ minutes: m }), s)).toEqual({ cmd: "breakEnd" });
		}
	});
	it("a timer on another scene is not a break", () => {
		const starting = { ...base, scene: "starting" as const, timerLeft: 300, timerScene: true };
		expect(commandFor(breakSpec({ minutes: 10 }), starting)).toEqual({ cmd: "break", arg: 10 });
		// Under Panic the slate is up: Break keys go back to starting a break (the app refuses it).
		const safe = { ...base, scene: "break" as const, onAir: "safe" as const, panic: "on" as const };
		expect(commandFor(breakSpec({ minutes: 10 }), safe)).toEqual({ cmd: "break", arg: 10 });
	});
	it("Panic sends panic on every press, whatever the state", () => {
		for (const p of ["off", "armed", "on", "confirming"] as const) {
			expect(commandFor({ kind: "panic" }, { ...base, panic: p })).toEqual({ cmd: "panic" });
		}
	});

	it("builds the wire messages the app parses", () => {
		expect(JSON.parse(cmdMessage("c1", { cmd: "scene", arg: "live-board" }))).toEqual({
			t: "cmd",
			id: "c1",
			cmd: "scene",
			arg: "live-board",
		});
		expect(JSON.parse(cmdMessage("c2", { cmd: "break", arg: 10 }))).toEqual({ t: "cmd", id: "c2", cmd: "break", arg: 10 });
		expect(JSON.parse(cmdMessage("c3", { cmd: "panic" }))).toEqual({ t: "cmd", id: "c3", cmd: "panic" });
	});

	it("parses the app's state and ack frames", () => {
		const s = parseIncoming(JSON.stringify({ ...base, breakLeft: 95, panic: "armed", armedMs: 1200 }));
		expect(s).toMatchObject({ t: "state", state: { breakLeft: 95, panic: "armed", armedMs: 1200 } });
		const t = parseIncoming(JSON.stringify({ ...base, scene: "coming-up", timerLeft: 42, timerScene: true }));
		expect(t).toMatchObject({ state: { breakLeft: null, timerLeft: 42, timerScene: true } });
		// An app from before timers: no timer fields.
		const { timerLeft: _l, timerScene: _s, ...old } = base;
		expect(parseIncoming(JSON.stringify(old))).toMatchObject({ state: { timerLeft: null, timerScene: false } });
		expect(parseIncoming('{"t":"ack","id":"c1","ok":true}')).toEqual({ t: "ack", id: "c1", ok: true, err: undefined });
		expect(parseIncoming('{"t":"ack","id":"c1","ok":false,"err":"bad"}')).toMatchObject({ ok: false, err: "bad" });
		expect(parseIncoming('{"t":"state","v":1,"scene":"nope","panic":"off"}')).toBeNull();
		expect(parseIncoming("[]")).toBeNull();
	});
});

class FakeKey implements KeyHandle {
	images: string[] = [];
	alerts = 0;
	constructor(readonly id: string) {}
	setImage(svg: string): void {
		this.images.push(svg);
	}
	showAlert(): void {
		this.alerts++;
	}
}

class FakeLink implements LinkLike {
	v: View = { health: "live", state: base, ageMs: 0 };
	sent: CommandSpec[] = [];
	result: SendResult = { ok: true };
	listeners = new Set<() => void>();
	view(): View {
		return this.v;
	}
	async send(c: CommandSpec): Promise<SendResult> {
		if (this.v.health !== "live") return { ok: false, err: "offline" };
		this.sent.push(c);
		return this.result;
	}
	onChange(fn: () => void): () => void {
		this.listeners.add(fn);
		return () => this.listeners.delete(fn);
	}
	emit(): void {
		for (const f of this.listeners) f();
	}
}

describe("Controller", () => {
	const spec = (s: string): KeySpec => sceneSpec({ scene: s });

	it("draws a key when it appears and redraws every key on a state change", () => {
		const link = new FakeLink();
		const c = new Controller(link, 1_000_000);
		c.start();
		const a = new FakeKey("a");
		const b = new FakeKey("b");
		c.register(a, spec("live"));
		c.register(b, spec("results"));
		expect(a.images).toHaveLength(1);
		expect(a.images[0]).toContain("On air");
		expect(b.images[0]).not.toContain("On air");
		link.v = { health: "live", state: { ...base, scene: "results" }, ageMs: 0 };
		link.emit();
		expect(a.images[1]).not.toContain("On air");
		expect(b.images[1]).toContain("On air");
		c.stop();
	});

	it("does not call setImage again when nothing changed", () => {
		const link = new FakeLink();
		const c = new Controller(link, 1_000_000);
		const a = new FakeKey("a");
		c.register(a, spec("live"));
		c.renderAll();
		c.renderAll();
		expect(a.images).toHaveLength(1);
	});

	it("redraws on its own tick so countdowns move", async () => {
		const link = new FakeLink();
		link.v = { health: "live", state: { ...base, scene: "break", breakLeft: 90, timerLeft: 90 }, ageMs: 0 };
		const c = new Controller(link, 15);
		c.start();
		const k = new FakeKey("k");
		c.register(k, breakSpec({ minutes: 5 }));
		link.v = { ...link.v, ageMs: 2000 };
		await new Promise((r) => setTimeout(r, 60));
		c.stop();
		expect(k.images.length).toBeGreaterThanOrEqual(2);
		expect(k.images.at(-1)).toContain("01:28");
	});

	it("changes a key when its settings change, and forgets it when it disappears", () => {
		const link = new FakeLink();
		const c = new Controller(link, 1_000_000);
		const k = new FakeKey("k");
		c.register(k, breakSpec({ minutes: 5 }));
		expect(k.images[0]).toContain("5 min");
		c.update("k", breakSpec({ minutes: 15 }));
		expect(k.images[1]).toContain("15 min");
		c.unregister("k");
		expect(c.size()).toBe(0);
		c.renderAll();
		expect(k.images).toHaveLength(2);
	});

	it("a press sends the command and shows no alert on success", async () => {
		const link = new FakeLink();
		const c = new Controller(link);
		const k = new FakeKey("k");
		c.register(k, spec("results"));
		await c.press("k");
		expect(link.sent).toEqual([{ cmd: "scene", arg: "results" }]);
		expect(k.alerts).toBe(0);
	});

	it("a press while offline or stale alerts and sends nothing", async () => {
		for (const health of ["offline", "nodata"] as const) {
			const link = new FakeLink();
			link.v = { health, state: base, ageMs: 0 };
			const c = new Controller(link);
			const k = new FakeKey("k");
			c.register(k, { kind: "panic" });
			await c.press("k");
			expect(link.sent).toEqual([]);
			expect(k.alerts).toBe(1);
		}
	});

	it("an ack with ok:false alerts the key", async () => {
		const link = new FakeLink();
		link.result = { ok: false, err: "busy" };
		const c = new Controller(link);
		const k = new FakeKey("k");
		c.register(k, { kind: "replay" });
		await c.press("k");
		expect(link.sent).toEqual([{ cmd: "replay" }]);
		expect(k.alerts).toBe(1);
	});

	it("an unassigned scene key alerts and sends nothing", async () => {
		const link = new FakeLink();
		const c = new Controller(link);
		const k = new FakeKey("k");
		c.register(k, { kind: "scene", scene: null });
		await c.press("k");
		expect(link.sent).toEqual([]);
		expect(k.alerts).toBe(1);
	});

	it("Break presses follow the rule: start when idle, end while running", async () => {
		const link = new FakeLink();
		const c = new Controller(link);
		const k = new FakeKey("k");
		c.register(k, breakSpec({ minutes: 10 }));
		await c.press("k");
		link.v = { health: "live", state: { ...base, scene: "break", breakLeft: 600, timerLeft: 600 }, ageMs: 0 };
		await c.press("k");
		link.v = { health: "live", state: { ...base, scene: "break" }, ageMs: 0 };
		await c.press("k");
		expect(link.sent).toEqual([{ cmd: "break", arg: 10 }, { cmd: "breakEnd" }, { cmd: "breakEnd" }]);
	});

	it("pressing an unknown key does nothing", async () => {
		const link = new FakeLink();
		await new Controller(link).press("ghost");
		expect(link.sent).toEqual([]);
	});
});
