import WebSocket from "ws";

import { cmdMessage, MAX_ID, parseIncoming, type CommandSpec, type DeckState } from "./protocol.js";

/**
 * live    open, a state is held and something (state or pong) was heard within `staleMs`
 * nodata  open, but no state yet or nothing heard for `staleMs`
 * offline no open socket
 */
export type Health = "live" | "nodata" | "offline";

export interface View {
	health: Health;
	state: DeckState | null;
	/** Milliseconds since `state` arrived, for local countdowns. */
	ageMs: number;
}

export type SendResult = { ok: true } | { ok: false; err: string };

export interface LinkOptions {
	url?: string;
	backoffMinMs?: number;
	backoffMaxMs?: number;
	/** No traffic for this long on an open socket means stale. */
	staleMs?: number;
	/** The app pushes state only on change, so the link pings to prove it is alive. 0 disables. */
	pingMs?: number;
	ackTimeoutMs?: number;
	checkMs?: number;
}

export const DEFAULT_URL = "ws://127.0.0.1:4777/deck/ws";

interface Pending {
	resolve: (r: SendResult) => void;
	timer: ReturnType<typeof setTimeout>;
}

/**
 * One WebSocket to the app. Keeps the latest state, reconnects with backoff and never queues a
 * command: when the link is not live, `send` refuses at once and writes nothing.
 * No Origin header is sent (the `ws` client sends none), which the app requires.
 */
export class DeckLink {
	private readonly o: Required<LinkOptions>;
	private ws: WebSocket | null = null;
	private state: DeckState | null = null;
	private stateAt = 0;
	private lastHeard = 0;
	private health: Health = "offline";
	private attempt = 0;
	private stopped = true;
	private seq = 0;
	private readonly salt = Math.random().toString(36).slice(2, 8);
	private readonly pending = new Map<string, Pending>();
	private readonly listeners = new Set<() => void>();
	private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
	private watchTimer: ReturnType<typeof setInterval> | null = null;
	private pingTimer: ReturnType<typeof setInterval> | null = null;

	constructor(opts: LinkOptions = {}) {
		this.o = {
			url: DEFAULT_URL,
			backoffMinMs: 1000,
			backoffMaxMs: 5000,
			staleMs: 6000,
			pingMs: 2000,
			ackTimeoutMs: 3000,
			checkMs: 500,
			...opts,
		};
	}

	start(): void {
		if (!this.stopped) return;
		this.stopped = false;
		this.watchTimer = setInterval(() => this.check(), this.o.checkMs);
		this.connect();
	}

	stop(): void {
		this.stopped = true;
		if (this.reconnectTimer) clearTimeout(this.reconnectTimer);
		if (this.watchTimer) clearInterval(this.watchTimer);
		this.reconnectTimer = this.watchTimer = null;
		const ws = this.ws;
		this.ws = null;
		this.dropSocket(ws);
		this.failPending("stopped");
		this.refresh();
	}

	/** Called on every message, pong and health change; listeners dedupe by what they draw. */
	onChange(fn: () => void): () => void {
		this.listeners.add(fn);
		return () => this.listeners.delete(fn);
	}

	view(now = Date.now()): View {
		return { health: this.health, state: this.state, ageMs: this.state ? Math.max(0, now - this.stateAt) : 0 };
	}

	/** Sends one command with a fresh id, only if the link is live. Resolves with the ack. */
	send(c: CommandSpec): Promise<SendResult> {
		this.refresh();
		const ws = this.ws;
		if (this.health !== "live" || !ws || ws.readyState !== WebSocket.OPEN) {
			return Promise.resolve({ ok: false, err: this.health === "offline" ? "offline" : "no data" });
		}
		const id = `sd-${this.salt}-${++this.seq}`.slice(0, MAX_ID);
		return new Promise<SendResult>((resolve) => {
			const timer = setTimeout(() => {
				this.pending.delete(id);
				resolve({ ok: false, err: "no ack" });
			}, this.o.ackTimeoutMs);
			this.pending.set(id, { resolve, timer });
			try {
				ws.send(cmdMessage(id, c), (err) => {
					if (err) this.settle(id, { ok: false, err: "send failed" });
				});
			} catch {
				this.settle(id, { ok: false, err: "send failed" });
			}
		});
	}

	private settle(id: string, r: SendResult): void {
		const p = this.pending.get(id);
		if (!p) return;
		clearTimeout(p.timer);
		this.pending.delete(id);
		p.resolve(r);
	}

	private failPending(err: string): void {
		for (const id of [...this.pending.keys()]) this.settle(id, { ok: false, err });
	}

	private connect(): void {
		if (this.stopped) return;
		let ws: WebSocket;
		try {
			ws = new WebSocket(this.o.url, { perMessageDeflate: false, handshakeTimeout: 3000 });
		} catch {
			this.scheduleReconnect();
			return;
		}
		this.ws = ws;
		ws.on("open", () => {
			if (this.ws !== ws) return;
			this.lastHeard = Date.now();
			this.attempt = 0;
			this.startPing(ws);
			this.refresh();
		});
		ws.on("message", (data, isBinary) => {
			if (this.ws !== ws) return;
			this.lastHeard = Date.now();
			if (!isBinary) this.onText(data.toString());
			this.refresh();
		});
		ws.on("pong", () => {
			if (this.ws !== ws) return;
			this.lastHeard = Date.now();
			this.refresh();
		});
		ws.on("error", () => {
			// The close event follows.
		});
		ws.on("close", () => {
			if (this.ws !== ws) return;
			this.ws = null;
			this.dropSocket(null);
			this.failPending("link lost");
			this.refresh();
			this.scheduleReconnect();
		});
	}

	private onText(text: string): void {
		const m = parseIncoming(text);
		if (!m) return;
		if (m.t === "state") {
			this.state = m.state;
			this.stateAt = Date.now();
		} else {
			this.settle(m.id, m.ok ? { ok: true } : { ok: false, err: m.err ?? "refused" });
		}
	}

	private startPing(ws: WebSocket): void {
		if (this.pingTimer) clearInterval(this.pingTimer);
		this.pingTimer = null;
		if (this.o.pingMs <= 0) return;
		this.pingTimer = setInterval(() => {
			if (ws.readyState === WebSocket.OPEN) {
				try {
					ws.ping();
				} catch {
					// ignore
				}
			}
		}, this.o.pingMs);
	}

	/** Stops the ping timer and kills a socket that is still around. */
	private dropSocket(ws: WebSocket | null): void {
		if (this.pingTimer) clearInterval(this.pingTimer);
		this.pingTimer = null;
		if (ws) {
			try {
				ws.terminate();
			} catch {
				// ignore
			}
		}
	}

	private scheduleReconnect(): void {
		if (this.stopped || this.reconnectTimer) return;
		const delay = Math.min(this.o.backoffMaxMs, this.o.backoffMinMs * 2 ** this.attempt);
		this.attempt = Math.min(this.attempt + 1, 10);
		this.reconnectTimer = setTimeout(() => {
			this.reconnectTimer = null;
			this.connect();
		}, delay);
	}

	/** Periodic check: marks the link stale, and forces a reconnect if it stays silent. */
	private check(): void {
		const ws = this.ws;
		if (ws && ws.readyState === WebSocket.OPEN && Date.now() - this.lastHeard >= this.o.staleMs * 2) {
			ws.terminate(); // the close event reconnects
		}
		this.refresh();
	}

	private compute(): Health {
		const ws = this.ws;
		if (!ws || ws.readyState !== WebSocket.OPEN) return "offline";
		if (!this.state || Date.now() - this.lastHeard >= this.o.staleMs) return "nodata";
		return "live";
	}

	private refresh(): void {
		this.health = this.compute();
		for (const fn of [...this.listeners]) fn();
	}
}
