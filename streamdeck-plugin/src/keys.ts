import { SCENES, isSceneId, type CommandSpec, type DeckState, type SceneId } from "./protocol.js";

/** What a key is. Settings from the property inspector are turned into one of these. */
export type KeySpec =
	| { kind: "scene"; scene: SceneId | null }
	| { kind: "auto" }
	| { kind: "replay" }
	| { kind: "graphics" }
	| { kind: "break"; minutes: BreakMinutes }
	| { kind: "panic" };

/** A Break key's length; 0 is "No timer". */
export const BREAK_CHOICES = [0, 5, 10, 15] as const;
export type BreakMinutes = (typeof BREAK_CHOICES)[number];

export function sceneSpec(settings: { scene?: unknown }): KeySpec {
	return { kind: "scene", scene: isSceneId(settings.scene) ? settings.scene : null };
}

export function breakSpec(settings: { minutes?: unknown }): KeySpec {
	const raw = settings.minutes;
	const m = raw === undefined || raw === null || raw === "" ? NaN : Number(raw);
	const minutes = (BREAK_CHOICES as readonly number[]).includes(m) ? (m as BreakMinutes) : 5;
	return { kind: "break", minutes };
}

export function sceneLabel(id: SceneId): string {
	return SCENES.find((s) => s.id === id)?.label ?? id;
}

/** A break is on: Break is the scene on air (timer or not) and the Panic slate is not up. */
export function breakRunning(state: DeckState): boolean {
	return state.scene === "break" && state.onAir !== "safe";
}

/** Seconds left on a running break's timer, ticking down locally from the last state message;
 * null when no break runs or it has no timer. */
export function breakSecondsLeft(state: DeckState, ageMs: number): number | null {
	if (!breakRunning(state) || state.breakLeft === null) return null;
	return Math.max(0, state.breakLeft - Math.floor(ageMs / 1000));
}

/** Milliseconds left on an armed Panic press, ticking down locally. 0 when expired. */
export function armedMsLeft(state: DeckState, ageMs: number): number {
	return Math.max(0, state.armedMs - ageMs);
}

/** The scene that is really on air: Panic means the slate, a replay means the replay scene. */
export function onAirScene(state: DeckState): SceneId | null {
	if (state.onAir === "safe") return null;
	if (state.onAir === "replay") return "replay";
	return state.scene;
}

/**
 * The command a key press sends, or null when there is nothing to send (an unassigned scene key).
 *
 * Break rule: while no break runs, a Break key starts its own length (`break` with 5, 10 or 15,
 * or with no argument for "No timer"). While a break runs (the scene on air is Break, with or
 * without a timer), every Break key shows the same countdown (or "On break") and pressing ANY of
 * them sends `breakEnd`, which ends the break and returns to live. Starting a different length
 * means ending first. The app's `timer`, `timerAdjust` and `timerClear` are not used by the keys.
 */
export function commandFor(spec: KeySpec, state: DeckState | null): CommandSpec | null {
	switch (spec.kind) {
		case "scene":
			return spec.scene ? { cmd: "scene", arg: spec.scene } : null;
		case "auto":
			return { cmd: "auto", arg: "toggle" };
		case "replay":
			return { cmd: "replay" };
		case "graphics":
			return { cmd: "graphics" };
		case "break":
			if (state && breakRunning(state)) return { cmd: "breakEnd" };
			return spec.minutes === 0 ? { cmd: "break" } : { cmd: "break", arg: spec.minutes };
		case "panic":
			// Every press is sent; the app enforces the two-press rule.
			return { cmd: "panic" };
	}
}
