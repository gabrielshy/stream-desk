/** Wire format of the Stream Desk deck link (see crates/sd-core/src/deck.rs). */

export const SCENES = [
	{ id: "live", label: "Live" },
	{ id: "live-board", label: "Leaderboard" },
	{ id: "replay", label: "Replay" },
	{ id: "coming-up", label: "Coming up" },
	{ id: "flight", label: "Flight intro" },
	{ id: "starting", label: "Starting soon" },
	{ id: "break", label: "Break" },
	{ id: "results", label: "Results" },
	{ id: "thanks", label: "Thanks" },
] as const;

export type SceneId = (typeof SCENES)[number]["id"];

export function isSceneId(v: unknown): v is SceneId {
	return typeof v === "string" && SCENES.some((s) => s.id === v);
}

export type PanicState = "off" | "armed" | "on" | "confirming";
export type OnAir = "live" | "replay" | "safe";

export interface DeckState {
	t: "state";
	v: 1;
	scene: SceneId;
	onAir: OnAir;
	auto: boolean;
	autoPaused: boolean;
	graphics: boolean;
	panic: PanicState;
	/** Time left on an armed Panic press, ms; 0 unless panic is "armed". */
	armedMs: number;
	/** Seconds left on the break's timer: null when Break is not on air or has no timer. */
	breakLeft: number | null;
	/** Seconds left on the timer of whatever scene is on air, null without one. */
	timerLeft: number | null;
	/** The scene on air can take a timer (Break, Starting soon, Coming up). */
	timerScene: boolean;
	replay: boolean;
	links: { liftingcast: string; obs: string; stream: string };
}

export type DeckCommandName =
	| "scene"
	| "auto"
	| "replay"
	| "graphics"
	| "break"
	| "breakAdjust"
	| "breakEnd"
	| "timer"
	| "timerAdjust"
	| "timerClear"
	| "panic";

export interface CommandSpec {
	cmd: DeckCommandName;
	arg?: string | number;
}

/** Longest request id the app accepts. */
export const MAX_ID = 64;

/** The `cmd` message for a command; `id` must be fresh for each send. */
export function cmdMessage(id: string, c: CommandSpec): string {
	const m: Record<string, unknown> = { t: "cmd", id, cmd: c.cmd };
	if (c.arg !== undefined) m.arg = c.arg;
	return JSON.stringify(m);
}

export type Incoming =
	| { t: "state"; state: DeckState }
	| { t: "ack"; id: string; ok: boolean; err?: string };

/** Parses one text frame from the app. Returns null for anything not understood. */
export function parseIncoming(text: string): Incoming | null {
	let v: unknown;
	try {
		v = JSON.parse(text);
	} catch {
		return null;
	}
	if (typeof v !== "object" || v === null) return null;
	const o = v as Record<string, unknown>;
	if (o.t === "state") {
		if (o.v !== 1 || !isSceneId(o.scene)) return null;
		const panic = o.panic;
		if (panic !== "off" && panic !== "armed" && panic !== "on" && panic !== "confirming") return null;
		const onAir: OnAir = o.onAir === "replay" || o.onAir === "safe" ? o.onAir : "live";
		const num = (x: unknown, d: number) => (typeof x === "number" && Number.isFinite(x) ? x : d);
		const secs = (x: unknown) => (typeof x === "number" && Number.isFinite(x) ? Math.max(0, x) : null);
		const state: DeckState = {
			t: "state",
			v: 1,
			scene: o.scene,
			onAir,
			auto: o.auto === true,
			autoPaused: o.autoPaused === true,
			graphics: o.graphics !== false,
			panic,
			armedMs: num(o.armedMs, 0),
			breakLeft: secs(o.breakLeft),
			timerLeft: secs(o.timerLeft),
			timerScene: o.timerScene === true,
			replay: o.replay === true,
			links: (o.links as DeckState["links"]) ?? { liftingcast: "unknown", obs: "unknown", stream: "unknown" },
		};
		return { t: "state", state };
	}
	if (o.t === "ack" && typeof o.id === "string" && typeof o.ok === "boolean") {
		return { t: "ack", id: o.id, ok: o.ok, err: typeof o.err === "string" ? o.err : undefined };
	}
	return null;
}
