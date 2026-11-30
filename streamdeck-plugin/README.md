# Stream Desk plugin for Stream Deck

A thin client for the Stream Desk app. Keys send commands over the app's local deck link
(`ws://127.0.0.1:4777/deck/ws`) and every key redraws itself from the state the app pushes. The
plugin holds no desk logic: the app owns the Panic two-press rule, break timing and scene logic.

Plugin id `com.streamdesk.deck`. SDK `@elgato/streamdeck` 3.x, manifest `SDKVersion` 3,
`Software.MinimumVersion` 7.1, `Nodejs.Version` 24, Windows only. Needs Node.js 24 or newer to build.

## Build

```
cd streamdeck-plugin
npm install
npm run build      # bundles src/ into com.streamdesk.deck.sdPlugin/bin/plugin.js
npm test           # 100+ tests, no Stream Deck needed
npm run typecheck
npm run validate   # npx streamdeck validate
npm run pack       # writes dist/com.streamdesk.deck.streamDeckPlugin
```

The CLI (`@elgato/cli`) is a local devDependency; nothing is installed globally. Do not run
`streamdeck link` or `streamdeck dev` on a machine whose Stream Deck setup you want left alone: they
register the plugin folder with the Stream Deck software.

TypeScript is pinned to 5.9 because `@rollup/plugin-typescript` does not run on TypeScript 7.

## Install on the stream laptop

1. Copy `dist/com.streamdesk.deck.streamDeckPlugin` to the laptop (Stream Deck software 7.1 or newer).
2. Double-click it. Stream Deck is expected to offer to install it. **Unverified:** Elgato's docs I read
   (distribution guide, `pack` command page) do not describe double-click installation, a developer-mode
   requirement or signing for plugins outside the Marketplace.
3. What the docs do say: "Plugins are packaged into `.streamDeckPlugin` files using the Stream Deck CLI"
   and the file can be sent "directly to users" (SDK distribution guide). Developer mode is documented only
   for debugging property inspectors ("developer mode must be enabled", SDK UI guide). Whether a
   non-Marketplace plugin shows a warning or needs anything extra is **unverified**: try it on the laptop.
4. After installing, a "Stream Desk" category appears in the action list.

## Keys and the default layout

Drag actions from the "Stream Desk" category onto the 15 keys:

| | 1 | 2 | 3 | 4 | 5 |
|---|---|---|---|---|---|
| Row 1 | Auto | Replay | Hide graphics | (empty) | Panic |
| Row 2 | Scene: Live | Scene: Leaderboard | Scene: Coming up | Scene: Flight intro | Scene: Starting soon |
| Row 3 | Scene: Results | Scene: Thanks | Break: 5 | Break: 10 | Break: 15 |

Scene and Break have a setting (shown below the key preview): pick the scene, or No timer, 5, 10 or 15
minutes.
Scene offers all nine scenes (including Replay and Break), so the layout can be changed freely.

Key behaviour:

- Colour rule on every key: red only for on air and Panic, green only for Auto on, amber only for warnings
  (Auto paused, graphics hidden, Offline); unavailable keys are dimmed grey. Flat #141414 keys, system fonts
  (Segoe UI Semibold, Consolas for the countdown) because the Stream Deck software draws them.
- Scene: solid red with "On air" when it is on air. During a replay the Replay scene counts as on air;
  while Panic holds the slate no scene does.
- Auto: green frame "On" / grey "Off" / amber frame "Paused" (from `autoPaused`). Press toggles.
- Replay: solid red and "Playing" while a replay plays.
- Hide graphics: amber frame and "Hidden" when graphics are off.
- Break rule (one rule for all Break keys): when no break runs, pressing a Break key starts its own length
  (`break` with 5, 10 or 15, or with no argument for No timer). A break runs while the scene on air is
  `break` (timer or not; not while Panic holds the slate). Then every Break key shows the same `mm:ss`
  countdown when `breakLeft` is a number (ticking locally each second, corrected by every state message),
  else "On break", with "End break" under it (white frame); pressing any of them sends `breakEnd`, which ends the break.
  To change the length, end the break and start another, or adjust the timer in the app.
- Panic: every press is sent; the app decides. Idle is a red outline with "Press twice". Armed is solid red
  with a white frame, "Press again" and the seconds left; "Slate on air" (also red, white frame) while the
  slate is up. There is no way to leave Panic from the deck: do it on the laptop.
- Offline or no data: the key is dimmed with an amber "Offline" (no connection) or grey "No data" (no state yet, or
  nothing heard for 6 s). A press then shows the key's alert and sends nothing. Commands are never queued.
  A refused command (`ack` with `ok:false`) or a missing ack (3 s) also shows the alert.

Staleness: the app pushes state only when it changes (and does not resend identical state), so a quiet desk
is silent. The plugin therefore pings the socket every 2 s and counts the pong as proof of life. If the app
did not answer WebSocket pings, an idle desk would show "No data" after 6 s: **unverified against the real
app** (see the checklist at the end).

## Profile

The SDK can ship a ready-made key layout, but a profile is exported from the Stream Deck software, so this
folder does not contain one and the manifest has no `Profiles` entry yet. Doing it later:

1. Install the plugin, build the layout above on a Stream Deck of the model you use.
2. In Stream Deck preferences open the Profiles tab, right-click the profile and choose Export. This writes a
   `.streamDeckProfile` file (SDK profiles guide).
3. Put the file inside `com.streamdesk.deck.sdPlugin/`, for example `com.streamdesk.deck.sdPlugin/Stream Desk.streamDeckProfile`.
4. Add to `manifest.json`:
   `"Profiles": [{ "Name": "Stream Desk", "DeviceType": 0, "Readonly": false, "DontAutoSwitchWhenInstalled": false }]`
   `Name` is the path relative to the manifest without the extension. `DeviceType` is an integer 0 to 13
   (0 is the example in the guide: check the manifest reference for the number that matches your model;
   device types are listed there). `AutoInstall: false` delays the install prompt (guide).
5. `npm run validate`, then `npm run pack`.

## Check the link

With the Stream Desk app running:

```
curl http://127.0.0.1:4777/deck/state
```

It returns the state JSON (the same message the plugin receives), or 404 `no state yet` before the app has
published one. A browser cannot reach `/deck/*` (any request with an `Origin` header gets 403); the plugin
sends none. Plugin logs are in `com.streamdesk.deck.sdPlugin/logs/` once installed.

## Layout of this folder

- `src/protocol.ts` wire types, command builder, parser. `src/link.ts` the WebSocket link.
  `src/keys.ts` key kinds, break rule, command for a press. `src/render.ts` SVG keys.
  `src/controller.ts` redraw and press handling (no SDK). `src/actions.ts` the SDK classes. `src/plugin.ts` entry.
- `com.streamdesk.deck.sdPlugin/` manifest, property inspectors (`ui/`), icons (`imgs/`, drawn by
  `src/render.ts` itself: `node icons-src/build-icons.mjs` compiles the renderer and rasterises with Edge; add
  `--sheets <dir>` for contact sheets of every state), and the build output `bin/` (ignored by git).
- `test/` vitest suites: link against a mock server, renderer, commands and controller.
