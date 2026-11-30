import { commandFor, type KeySpec } from "./keys.js";
import type { DeckLink } from "./link.js";
import { renderKey } from "./render.js";

/** The little the controller needs from one key. The SDK action is wrapped to this. */
export interface KeyHandle {
	readonly id: string;
	/** Receives the SVG markup; the wrapper encodes it for the SDK. */
	setImage(svg: string): unknown;
	showAlert(): unknown;
}

interface Entry {
	handle: KeyHandle;
	spec: KeySpec;
	lastSvg: string | null;
}

/** Subset of DeckLink the controller uses, so tests can pass a fake. */
export type LinkLike = Pick<DeckLink, "view" | "send" | "onChange">;

/**
 * Owns every visible key: redraws all of them on each state or health change and once a second
 * (countdowns), and turns presses into commands. No Stream Deck runtime is needed.
 */
export class Controller {
	private readonly keys = new Map<string, Entry>();
	private timer: ReturnType<typeof setInterval> | null = null;
	private off: (() => void) | null = null;

	constructor(
		private readonly link: LinkLike,
		private readonly tickMs = 1000,
	) {}

	start(): void {
		if (this.timer) return;
		this.off = this.link.onChange(() => this.renderAll());
		this.timer = setInterval(() => this.renderAll(), this.tickMs);
	}

	stop(): void {
		if (this.timer) clearInterval(this.timer);
		this.timer = null;
		this.off?.();
		this.off = null;
	}

	register(handle: KeyHandle, spec: KeySpec): void {
		const e: Entry = { handle, spec, lastSvg: null };
		this.keys.set(handle.id, e);
		this.render(e);
	}

	update(id: string, spec: KeySpec): void {
		const e = this.keys.get(id);
		if (!e) return;
		e.spec = spec;
		this.render(e);
	}

	unregister(id: string): void {
		this.keys.delete(id);
	}

	size(): number {
		return this.keys.size;
	}

	renderAll(): void {
		for (const e of this.keys.values()) this.render(e);
	}

	/** A key press: sends the command if the link is live, otherwise (or on a refusal) alerts. */
	async press(id: string): Promise<void> {
		const e = this.keys.get(id);
		if (!e) return;
		const view = this.link.view();
		const cmd = commandFor(e.spec, view.state);
		if (!cmd) {
			await e.handle.showAlert();
			return;
		}
		const r = await this.link.send(cmd);
		if (!r.ok) await e.handle.showAlert();
	}

	private render(e: Entry): void {
		const svg = renderKey(e.spec, this.link.view());
		if (svg === e.lastSvg) return;
		e.lastSvg = svg;
		try {
			const r = e.handle.setImage(svg);
			if (r instanceof Promise) r.catch(() => undefined);
		} catch {
			// The key may have gone away; the next willDisappear removes it.
		}
	}
}
