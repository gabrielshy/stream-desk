# Stream Desk

Stream management and automation for powerlifting meet livestreams, in one Windows app.

Stream Desk follows a meet on LiftingCast, puts the right graphics on screen at the right moment, and drives OBS for you: scene changes, instant replays, the leaderboard, breaks and results. One person can run a full broadcast and still do something else with their hands.

![The Live desk during a break, with demo data](docs/images/live-desk.png)

Every screenshot in this README uses invented lifters and the unbranded demo theme.

## Why I made it

I'm a photographer and videographer. When I cover a powerlifting meet I'm usually also the person responsible for the stream, and a meet stream is a lot of small jobs that all happen at once:

- The lifter changes every minute or so, and the name, weight class, attempt and weight on screen have to change with them.
- The clock starts, three lights come on, and viewers want to know straight away whether the lift was good.
- A good lift deserves a replay, and a replay means cutting a clip, switching scenes and switching back before the next lifter is on the platform.
- Between flights and lifts somebody has to put up the flight order, a break screen with a countdown, and the standings.
- Sponsors expect to be seen, and the audio must not be silent or clipping while all of that is going on.

Doing that by hand in OBS means one person sits at a laptop for eight hours clicking. I would rather be behind a camera. The tools I found each covered one piece: an overlay here, a replay plugin there, a scoreboard in a browser tab. Nothing tied them to the meet itself.

LiftingCast already knows everything the stream needs: who is up, what is on the bar, when the clock runs, what the referees decided. Stream Desk reads that and turns it into a broadcast. I built it for the meets I stream, so it is specific to powerlifting on purpose. It knows what a flight is, what "on deck" means, why bench comes after squat, and what a competition PR is.

## What it does

**Follows the meet.** Paste a LiftingCast meet link and press Connect. Stream Desk only ever reads from LiftingCast. It has no code that writes to it, and a test in this repo scans the source to keep it that way.

**Runs the graphics.** A theme pack is a web page that OBS shows as a browser source. The app serves it locally and pushes live data to it:

- Lifter bar with name, class, the three attempts, the clock and the referee lights
- On-deck and in-the-hole card
- "If successful" panel: where the lifter would move to in their class
- Leaderboard, with rows that move when a good lift changes the order
- Full-screen scenes: starting soon, coming up, flight intro, break, results, thanks for watching
- A sponsor plate that rotates through names or logos

**Drives OBS.** Stream Desk talks to OBS over its WebSocket server. "Set up OBS for me" creates the scenes and sources it needs. After that it switches scenes, saves and plays instant replays, keeps a named clip of every lift if you want one, watches the audio levels, and has a Panic button that puts a safe still on air.

**Automates the routine.** Each rule can be switched off, and most have a timing you can change:

| When | What happens |
|---|---|
| A new current lifter | Name, class, attempts, "if successful" place and the on-deck card update. Returns to Live if a full-screen graphic is up. |
| The clock starts | The clock in the lifter bar starts. |
| Three referee decisions | The lights and Good lift or No lift show, the attempt is marked, standings update. |
| A good lift | The leaderboard shows for a few seconds so viewers see the lifter move to their new place. |
| A decision, a few seconds later | The replay clip is saved and played, then back to Live. |
| The last lifter of a flight has lifted | The leaderboard shows, after the replay. |
| A new flight begins | Flight intro with the lifting order. |
| LiftingCast starts a break timer | Coming up, with the same countdown. |
| The lift changes | Coming up, with a countdown. |
| The last attempt of the session is decided | Results, then Thanks for watching. |
| No data for a while | The lifter bar, on-deck card and leaderboard hide, so a wrong name is never left on screen. The camera stays on air. |

![The Automation tab](docs/images/automation.png)

![The OBS tab](docs/images/obs.png)

**Stays controllable.** Automation is a switch, not a takeover. Everything it does can also be done by hand from the Live desk, from the keyboard (R for a replay, H to hide the graphics, Esc twice for Panic, all changeable), or from a Stream Deck. The plugin in this repo has six keys: Scene, Auto, Replay, Hide graphics, Break and Panic.

![The Stream Deck tab](docs/images/stream-deck.png)

**Helps the commentator.** An optional page for a tablet on the same network shows who is lifting, what is coming and each lifter's history.

**Knows the lifters.** Optionally, Stream Desk looks up each lifter's competition history through [Attempt](https://www.attemptpl.com) and shows bests on record and competition PRs. It is off until you turn it on, and the app works without it. A name match is not proof, so history only goes on screen when the checks rate the match as confident, or when you allow it.

![The Lifters tab, with invented lifters](docs/images/lifters.png)

**Lets you practise.** You do not need a live meet to learn it or to check a theme:

- **Demo meet**: a simulated meet with invented lifters.
- **Auto test**: three invented flights run through squat, bench and deadlift by themselves, so every automation rule fires at least once, with a checklist of what was actually seen.
- **Rehearse with this meet's roster**: once a meet is connected, its real lifters, flights and classes lift simulated attempts on your screen only, so you see exactly what viewers will see. Nothing reaches LiftingCast.
- **Recorded meet**: plays back a recorded session.

![The Auto test running, with its checklist](docs/images/auto-test.png)

## How I use it

**The week before.** I build or adjust the theme pack for the meet (colours, logos, sponsors), load it on the Meet setup tab, and run the Auto test with OBS open and the real camera plugged in. That one run shows every scene and every transition the meet will use.

**The morning of.** On the stream laptop:

1. Open OBS and Stream Desk. The OBS tab connects and checks the scenes, the replay buffer and the audio.
2. Paste the meet's LiftingCast link on Meet setup and press Connect.
3. Read the ready checks at the top of Meet setup. They say in plain words what is missing: no theme pack, OBS not connected, placeholder sponsors, no audio.
4. Put "Starting soon" on air and start the stream in OBS.

**During the meet.** Auto is on. Stream Desk follows the platform, and I shoot. The Stream Deck sits next to me for the things only a person can decide: an unplanned break, an extra replay of a big lift, hiding the graphics for a ceremony, or Panic if something goes wrong on camera.

**Afterwards.** If "Keep every lift" was on, there is a folder per session and flight with one clip per lift, named after the lifter, lift, attempt, weight and result, and a `lifts.csv` with one row per attempt, including each referee's cards. That makes the highlight edit much faster.

## On screen

The overlay as OBS shows it, with the demo theme over a grey stand-in for the camera:

![Overlay: the live scene](docs/images/overlay-live.jpg)

![Overlay: the leaderboard after a good lift](docs/images/overlay-leaderboard.jpg)

![Overlay: starting soon](docs/images/overlay-starting.jpg)

## Try it

You need Windows 11 and the Rust toolchain pinned in `rust-toolchain.toml` (rustup installs it for you).

```sh
cargo run -p stream-desk
```

Then, with no meet and no OBS:

1. Open **Meet setup**, press **Upload theme zip** and choose `stream-desk-demo-theme.zip` from this repo.
2. Under "Practice without a meet", switch **Run the Auto test** on.
3. Open `http://127.0.0.1:4777/overlay/index.html` in a browser to watch the graphics follow along.

To use it with OBS you also need:

- OBS Studio 28 or later with its WebSocket server turned on (Tools, WebSocket Server Settings).
- The Source Record plugin for OBS, if you want replays of the clean camera picture without graphics. Everything else works without it.
- Elgato's Stream Deck software, only if you use a Stream Deck.

The Stream Deck plugin is in `streamdeck-plugin/` (Node 24 or later): `npm install`, `npm run build`, `npm run pack`.

`scripts/package.sh` builds a release and packs the app, the demo theme, the plugin and a plain-text guide into one folder for the stream laptop. That guide is `scripts/read-me-first.txt`, and it is the best step-by-step for a first run.

## Theme packs

A theme pack is a zip with a `theme.json`, an `overlay/index.html` and its assets and fonts. The overlay is an ordinary web page: the app sends it JSON messages over a local WebSocket (`state`, `scene`, `countdown`, `sponsors` and a few more), and the page decides how everything looks and moves. A pack can be opened in a browser on its own to preview every scene with sample lifters.

`stream-desk-demo-theme.zip` is a complete pack with no branding, meant as a starting point. The messages are described in the pack's `README.txt` and in [`design/contract-v1-extensions.md`](design/contract-v1-extensions.md).

## What is in this repo

| Path | What it is |
|---|---|
| `app/` | The desktop app: the Live desk, Meet setup, Automation, OBS, Lifters, Stream Deck and Hotkeys tabs |
| `crates/sd-core/` | The automation engine and the meet simulator. No I/O, so it is tested without a meet or OBS |
| `crates/sd-model/` | The shared types: meet state, rules, commands |
| `crates/sd-liftingcast/` | The read-only LiftingCast reader |
| `crates/sd-obs/` | The OBS WebSocket client: scenes, replays, clips, audio |
| `crates/sd-server/` | The local server for the overlay, the commentator page and the Stream Deck |
| `crates/sd-theme/` | Theme pack import and checks |
| `crates/sd-settings/` | Settings, and passwords kept in Windows Credential Manager |
| `crates/sd-attempt/` | The optional lifter history client |
| `streamdeck-plugin/` | The Stream Deck plugin |
| `theme-packs/demo/` | The demo pack, unpacked, used by development builds and tests |

The interface is built with [Rune](https://github.com/anomalyco/rune).

## Privacy and safety

- Passwords (OBS, a private meet's LiftingCast password, the Attempt key) are stored in Windows Credential Manager. They are never written to the settings file or the logs.
- Nothing is sent anywhere except to OBS on your own machine, read requests to LiftingCast, and, only if you switch it on, Attempt.
- The lifters in the demo, the Auto test and the tests are invented. The recorded session used by the rehearsal tests comes from a public meet page and has had its lifter names replaced.

## Status

This is a working tool that I use and keep changing, not a finished product.

- Windows only.
- Built and tested for one platform per stream.
- It needs LiftingCast. Other meet software is not supported.
- OBS's built-in browser can be old, so theme packs avoid newer CSS features.

Stream Desk is not affiliated with LiftingCast, OBS, Elgato or USA Powerlifting.

## License

Copyright © 2026 Year by Year Media. All rights reserved.

The source is published so you can read it and see how it works. No license is granted to copy, modify or redistribute it. If you would like to use Stream Desk for your own meets, open an issue and ask.
