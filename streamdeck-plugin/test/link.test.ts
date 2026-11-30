import type { IncomingMessage } from "node:http";
import { afterEach, describe, expect, it } from "vitest";
import { WebSocketServer, type WebSocket } from "ws";

import { DeckLink } from "../src/link.js";

const STATE = {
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

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

async function waitFor(pred: () => boolean, ms = 3000): Promise<void> {
	const end = Date.now() + ms;
	while (!pred()) {
		if (Date.now() > end) throw new Error("timed out waiting");
		await sleep(10);
	}
}

/** A tiny stand-in for the app's /deck/ws endpoint. */
class Mock {
	wss!: WebSocketServer;
	port = 0;
	headers: IncomingMessage["headers"][] = [];
	urls: string[] = [];
	received: Record<string, unknown>[] = [];
	clients = new Set<WebSocket>();
	/** What to do with each incoming cmd. */
	onCmd: (m: Record<string, unknown>, ws: WebSocket) => void = (m, ws) =>
		ws.send(JSON.stringify({ t: "ack", id: m.id, ok: true }));
	/** State pushed to each new client; null pushes nothing. */
	initial: object | null = STATE;

	constructor(private readonly autoPong = true) {}

	async listen(port = 0): Promise<void> {
		this.wss = new WebSocketServer({ port, host: "127.0.0.1", autoPong: this.autoPong });
		await new Promise<void>((r) => this.wss.once("listening", () => r()));
		this.port = (this.wss.address() as { port: number }).port;
		this.wss.on("connection", (ws, req) => {
			this.headers.push(req.headers);
			this.urls.push(req.url ?? "");
			this.clients.add(ws);
			ws.on("close", () => this.clients.delete(ws));
			ws.on("message", (d) => {
				const m = JSON.parse(d.toString()) as Record<string, unknown>;
				this.received.push(m);
				this.onCmd(m, ws);
			});
			if (this.initial) ws.send(JSON.stringify(this.initial));
		});
	}

	push(o: object): void {
		for (const c of this.clients) c.send(JSON.stringify(o));
	}

	dropClients(): void {
		for (const c of this.clients) c.terminate();
	}

	async close(): Promise<void> {
		this.dropClients();
		await new Promise<void>((r) => this.wss.close(() => r()));
	}
}

const FAST = { backoffMinMs: 20, backoffMaxMs: 80, staleMs: 200, pingMs: 50, ackTimeoutMs: 300, checkMs: 20 };

let links: DeckLink[] = [];
let mocks: Mock[] = [];
afterEach(async () => {
	for (const l of links) l.stop();
	for (const m of mocks) await m.close().catch(() => undefined);
	links = [];
	mocks = [];
});

async function setup(autoPong = true, opts: Partial<typeof FAST> = {}): Promise<{ mock: Mock; link: DeckLink }> {
	const mock = new Mock(autoPong);
	await mock.listen();
	mocks.push(mock);
	const link = new DeckLink({ url: `ws://127.0.0.1:${mock.port}/deck/ws`, ...FAST, ...opts });
	links.push(link);
	return { mock, link };
}

describe("DeckLink", () => {
	it("receives the state the app pushes on connect and on change", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		expect(link.view().state?.scene).toBe("live");
		mock.push({ ...STATE, scene: "results", auto: true });
		await waitFor(() => link.view().state?.scene === "results");
		expect(link.view().state?.auto).toBe(true);
	});

	it("handshake carries no Origin header and a loopback Host, on the right path", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => mock.headers.length === 1);
		const h = mock.headers[0];
		expect("origin" in h).toBe(false);
		expect(h.host).toBe(`127.0.0.1:${mock.port}`);
		expect(mock.urls[0]).toBe("/deck/ws");
	});

	it("uses the documented address by default", async () => {
		const { DEFAULT_URL } = await import("../src/link.js");
		expect(DEFAULT_URL).toBe("ws://127.0.0.1:4777/deck/ws");
	});

	it("reconnects after the server drops it, and gets the state again", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		mock.initial = { ...STATE, scene: "thanks" };
		mock.dropClients();
		await waitFor(() => link.view().health === "offline");
		await waitFor(() => link.view().health === "live");
		expect(link.view().state?.scene).toBe("thanks");
		expect(mock.headers.length).toBe(2);
	});

	it("keeps retrying while the app is down and recovers when it returns", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		const port = mock.port;
		await mock.close();
		await waitFor(() => link.view().health === "offline");
		await sleep(150); // several failed attempts
		const again = new Mock();
		await again.listen(port);
		mocks.push(again);
		await waitFor(() => link.view().health === "live");
	});

	it("never queues a command while offline: it refuses and writes nothing", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		const port = mock.port;
		await mock.close();
		await waitFor(() => link.view().health === "offline");
		const r = await link.send({ cmd: "panic" });
		expect(r).toEqual({ ok: false, err: "offline" });
		const again = new Mock();
		await again.listen(port);
		mocks.push(again);
		await waitFor(() => link.view().health === "live");
		await sleep(150);
		expect(again.received).toEqual([]);
		expect(mock.received).toEqual([]);
	});

	it("refuses before the first connection too", async () => {
		const link = new DeckLink({ url: "ws://127.0.0.1:1/deck/ws", ...FAST });
		links.push(link);
		expect(await link.send({ cmd: "replay" })).toEqual({ ok: false, err: "offline" });
		link.start();
		expect(await link.send({ cmd: "replay" })).toEqual({ ok: false, err: "offline" });
	});

	it("an open socket with no state yet is 'nodata' and refuses commands", async () => {
		const { mock, link } = await setup();
		mock.initial = null;
		link.start();
		await waitFor(() => mock.clients.size === 1);
		await sleep(60);
		expect(link.view().health).toBe("nodata");
		expect(await link.send({ cmd: "replay" })).toEqual({ ok: false, err: "no data" });
		expect(mock.received).toEqual([]);
		mock.push(STATE);
		await waitFor(() => link.view().health === "live");
	});

	it("goes stale when nothing arrives, refuses commands, and recovers on traffic", async () => {
		const { mock, link } = await setup(false); // the mock never answers pings
		link.start();
		await waitFor(() => link.view().health === "live");
		await waitFor(() => link.view().health === "nodata");
		expect(link.view().state).not.toBeNull(); // the last state is kept
		const r = await link.send({ cmd: "panic" });
		expect(r).toEqual({ ok: false, err: "no data" });
		expect(mock.received).toEqual([]);
	});

	it("an idle but healthy app stays live because pongs count as traffic", async () => {
		const { link } = await setup(true);
		link.start();
		await waitFor(() => link.view().health === "live");
		await sleep(500); // well past staleMs with no state pushed
		expect(link.view().health).toBe("live");
	});

	it("a long-silent socket is dropped and reconnected", async () => {
		const { mock, link } = await setup(false);
		link.start();
		await waitFor(() => mock.headers.length >= 2, 4000);
		expect(link.view().state).not.toBeNull();
	});

	it("sends a well-formed cmd with a fresh id each time and resolves on ack", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		const a = await link.send({ cmd: "scene", arg: "results" });
		const b = await link.send({ cmd: "scene", arg: "results" });
		const c = await link.send({ cmd: "panic" });
		expect([a, b, c]).toEqual([{ ok: true }, { ok: true }, { ok: true }]);
		const ids = mock.received.map((m) => m.id as string);
		expect(new Set(ids).size).toBe(3);
		for (const id of ids) expect(id.length).toBeGreaterThan(0), expect(id.length).toBeLessThanOrEqual(64);
		expect(mock.received[0]).toMatchObject({ t: "cmd", cmd: "scene", arg: "results" });
		expect(mock.received[2]).toEqual({ t: "cmd", id: ids[2], cmd: "panic" });
	});

	it("surfaces an ack with ok:false and its error", async () => {
		const { mock, link } = await setup();
		mock.onCmd = (m, ws) => ws.send(JSON.stringify({ t: "ack", id: m.id, ok: false, err: "unknown scene" }));
		link.start();
		await waitFor(() => link.view().health === "live");
		expect(await link.send({ cmd: "scene", arg: "nope" })).toEqual({ ok: false, err: "unknown scene" });
	});

	it("an ack with ok:false and no text still reports a failure", async () => {
		const { mock, link } = await setup();
		mock.onCmd = (m, ws) => ws.send(JSON.stringify({ t: "ack", id: m.id, ok: false }));
		link.start();
		await waitFor(() => link.view().health === "live");
		const r = await link.send({ cmd: "replay" });
		expect(r.ok).toBe(false);
	});

	it("a missing ack fails after the timeout", async () => {
		const { mock, link } = await setup();
		mock.onCmd = () => undefined;
		link.start();
		await waitFor(() => link.view().health === "live");
		expect(await link.send({ cmd: "replay" })).toEqual({ ok: false, err: "no ack" });
	});

	it("a pending command fails at once if the link drops", async () => {
		const { mock, link } = await setup();
		mock.onCmd = (_m, ws) => ws.terminate();
		link.start();
		await waitFor(() => link.view().health === "live");
		const r = await link.send({ cmd: "replay" });
		expect(r.ok).toBe(false);
	});

	it("ignores garbage and unknown messages", async () => {
		const { mock, link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		for (const c of mock.clients) {
			c.send("not json");
			c.send(JSON.stringify({ t: "state", v: 2 }));
			c.send(JSON.stringify({ t: "wat" }));
		}
		await sleep(60);
		expect(link.view().state?.scene).toBe("live");
		expect(link.view().health).toBe("live");
	});

	it("reports ageMs since the last state", async () => {
		const { link } = await setup();
		link.start();
		await waitFor(() => link.view().health === "live");
		const t = Date.now();
		expect(link.view(t + 2500).ageMs).toBeGreaterThanOrEqual(2400);
	});
});
