# Overlay data contract v1: optional extensions

Decided 2026-11-21 after checking the development overlay against a real meet. Everything here is
OPTIONAL and backwards compatible: an app that does not send a field, or a pack that ignores it, must
keep working as before. All messages are JSON over the `/live` WebSocket, as in contract v1.

## Rules for the app (within plain v1)
- Never send a `state` whose `currentId` is null or not present in `lifters`. When there is no
  current lifter, send `{"type":"stale"}` once and stop resending `state`.
- `lifters` is always the current flight in lifting order (current lifter first, then the lifters
  still to come this round, then the rest of the flight). Rankings do NOT come from this list any
  more: they come from `standings` below.
- After a decision, the decided lifter stays `currentId` with `lights` set for 6 seconds (or until
  the next lifter's clock starts, whichever is first), even though LiftingCast has already called
  the next lifter. While the replay scene is on air the replayed lifter stays in `last`.
- `countdown` is sent as `{"type":"countdown","seconds":null}` when the scene on air has no timer.

## Additions to `state`
```json
{
  "type": "state",
  "...": "all v1 fields unchanged",
  "units": "kg",
  "next": [ {"id": "l2", "name": "Daniel Okafor", "team": "Eastgate Barbell", "weight": 212.5, "attempt": 2} ],
  "ifSuccessful": {"place": 2},
  "last": {"id": "l1", "name": "Mateo Villarreal", "team": "Riverside Barbell Club",
           "class": "Men's Raw Collegiate 82.5 kg", "lift": "squat", "attempt": 2, "weight": 205,
           "result": "good", "lights": ["good", "bad", "good"]},
  "flags": {"record": null, "attemptChange": false, "juryOverturned": false},
  "standings": {
    "division": "Men's Raw Collegiate 82.5 kg",
    "scoredBy": null,
    "rows": [ {"id": "l4", "name": "Elias Brandt", "team": "Riverside Strength", "place": 1,
               "squat": 210, "bench": 140, "dead": null, "subtotal": 350, "total": null,
               "bombedOut": false, "current": false} ]
  },
  "flightOrder": {"flight": "A", "lift": "squat",
                  "rows": [ {"id": "l1", "name": "Mateo Villarreal", "team": "Riverside Barbell Club",
                             "class": "Men's Raw Collegiate 82.5 kg", "lot": 14, "weight": 190} ]}
}
```
- `next`: on deck first, then in the hole (0, 1 or 2 entries). Takes over from any order the pack
  computes itself.
- `ifSuccessful`: the current lifter's place in their class, over the whole meet, if this attempt
  is good; `null` when it cannot be worked out.
- `last`: the most recently decided attempt. The replay scene names this lifter.
- `flags.record`: `null`, or one of `"state"`, `"american"`, `"regional"`, `"world"`.
- `standings`: the current lifter's division and weight class over the WHOLE meet, already ranked by
  the app. `rows[].squat/bench/dead` are best good lifts (`null` when none or when the division does
  not include that lift); `current` marks the lifter on the platform; `scoredBy` is `null` when the
  ranking is by total, otherwise the name of the formula the federation uses (the rows are then
  still ordered by total and the pack should not call them official).
- `flightOrder`: the whole flight in opening-attempt order, fixed when the flight starts.

## New messages
```json
{"type": "event", "meet": "Demo meet", "session": 2, "flight": "B",
 "flights": ["A", "B", "C"], "lift": "squat", "nextLift": "bench", "platform": "1"}
{"type": "stale"}
{"type": "replay", "speed": 1}
```
- `event`: sent after connecting to a meet and whenever one of its values changes. `nextLift` is
  `null` after deadlifts. Packs use it for "Session 2", "Flights A to C" and "Bench next" text
  instead of hard-coded words, and hide that text when no `event` has arrived.
- `stale`: hide lifter data now (lifter bar, on-deck card, leaderboard and any corner bug that
  names a lift or flight), exactly as after 20 s of silence. The next `state` shows it again.
- `replay`: playback speed of the replay about to go on air: `1`, `0.75` or `0.5`. Packs show a
  speed badge only when it is not `1`.

## Wipe transition (optional, decided 2026-11-21)
A full-screen branded wipe that hides the cut into and out of a replay. The pack draws it; the app
times the OBS scene change to happen while the screen is covered.

A pack that supports it declares it in `theme.json`:
```json
"transitions": { "wipe": { "coverMs": 450, "revealMs": 450, "maxHoldMs": 3000 } }
```
Messages (never replayed to late joiners):
```json
{"type": "wipe", "phase": "cover"}
{"type": "wipe", "phase": "reveal"}
{"type": "wipe", "phase": "clear"}
```
- `cover`: animate until the whole 1920x1080 frame is opaque, within `coverMs`, then HOLD covered.
- `reveal`: animate off within `revealMs`. A `reveal` with nothing covering does nothing.
- `clear`: remove the wipe at once with no animation (Panic, or the operator hid graphics).
- Safety: if no `reveal` or `clear` arrives within `maxHoldMs` of a `cover`, the pack reveals by
  itself, so a lost message can never leave the stream covered.
- The wipe sits above every scene's graphics and is not affected by `scene` messages. While
  covered, the pack must expect a `scene` message (live to replay or back) and apply it underneath.
- The app only sends `wipe` when the active pack declares it, the operator's "Replay wipe" setting
  is on, and graphics are visible. Sequence for a replay: `cover`, wait `coverMs` plus a small
  margin, switch the OBS scene and send `scene`, wait until the replay clip is at its start point,
  `reveal`. Without a wipe the cut is a plain cut, as before.
- Revised 2026-11-22: `reveal` may be a long, see-through animation (the development pack at the time tears
  marks open over the replay and zooms through the middle one, about 930 ms). So the app
  sends `reveal` no sooner than 150 ms after the scene change, and the pack must make nothing
  transparent before `reveal` arrives. Everything the pack plays after `reveal` fits in `revealMs`.
- The way back to live uses the wipe only when the operator chose "Wipe" for it (see "Replay exit"
  below). A `cover` that arrives while the replay scene is showing is that way back: the pack
  should answer its `reveal` with a short, plain uncover (no strike, no zoom).

## Replay exit: the live picture grows (optional, decided 2026-11-22)
The way back from a replay without a wipe. The replay scene shows the replay full screen with the
live camera in a small window. On the way back the replay graphics fade away, the live window grows
until it fills the frame (the app animates the camera in OBS), OBS cuts to the live scene unseen,
and the live graphics fade in.

A pack that supports it declares it in `theme.json`:
```json
"transitions": { "replayExit": { "clearMs": 200, "growMs": 700, "fadeInMs": 1200, "maxWaitMs": 3000 } }
```
Optionally with a border that rides on the growing picture (revised 2026-11-22: the replay and the
live picture show the same camera, so without a border the edge of the growing picture is hard to
see):
```json
"replayExit": { "clearMs": 200, "growMs": 800, "fadeInMs": 1200, "maxWaitMs": 3000,
                "frame": { "color": "#FFFFFF", "px": 6 } }
```
`frame.px` is in overlay pixels (1 to 24). The app draws the border in OBS, behind the camera item,
so it moves exactly with the picture. During `clearMs`, while the pack fades its own graphics, the
app fades the border in and lifts the live window slightly (about 4 % larger about its centre);
then the window and border grow to the full frame over `growMs`, where the border ends off screen.

One message (never replayed to late joiners):
```json
{"type": "replayExit"}
```
- On `replayExit`, while the replay scene is showing: fade out every graphic of the replay scene
  (label, lifter block, speed badge, reason tags and the frame around the live window) within
  `clearMs`, and stay empty. Nothing may cover the picture. In any other scene it does nothing.
- The next `scene` message (any scene but `replay`) is then applied with the whole of that scene's
  graphics starting invisible and fading in over `fadeInMs`, instead of the scene's usual entrance.
  The usual rules for what is shown still hold (no clock cell without a clock, and so on).
- Safety: if no `scene` arrives within `maxWaitMs`, fade the replay graphics back in.
- App sequence: `replayExit` and, at the same moment, one OBS animation: the lift and border over
  `clearMs`, then the camera item of the OBS replay scene grows from its window to the full frame
  over `growMs` (a strong ease in and out, one step per OBS video frame); when OBS
  confirms the last step, or 400 ms after `growMs` at the latest, switch OBS to the live scene and
  send `scene` (and whatever else was due); then put the camera item back in its window, off air.
- The app uses it when the pack declares it, the operator's "Back to live" setting is "Grow the
  live picture" (the default), graphics are visible, OBS is connected and the replay scene has a
  camera. Otherwise the way back is the wipe (setting "Wipe", pack declares one) or a plain cut. A
  replay cut short by the next lifter's clock is always a plain cut. If OBS cannot animate the
  camera, the app cuts at once and still sends `scene`; the pack fades in as above.

## Lifter history, personal records and the "If successful" panel (decided 2026-11-22, revised)
History comes from Attempt (attemptpl.com), looked up once before the meet and saved. All weights are
in the meet's own units (`state.units`). Wording on every surface is "on record" ("best on record",
"comp PR on record"), because the archive may be missing a meet. A PR is always called a comp PR
(owner, 2026-11-22): the history only knows competition lifts, and a lifter may have lifted more in
training.

### Who gets history: confidence, with a per-lifter switch
Every roster lifter has a match confidence, worked out by the app from the saved lookup:
- **high**: one profile with exactly that name, nothing against it (sex, federation, weight class,
  equipment), and every automatic check passes (state or region, how recent the record is, age
  division against the dates on the record, today's openers against the bests on record).
- **medium**: one profile, but a check raised a doubt.
- **low**: several plausible profiles, or a conflict.
- **none**: no profile found, or not looked up.

The operator's setting "Show history for" is "High confidence" (default), "High and medium" or
"Off". Per lifter the operator can force "Always show" (after checking a medium or low match by
hand), "Never show", or leave it on "Automatic". "Never show" and "Not this person" always win.
History for a lifter is either sent to everyone (viewers and commentators get the same message
stream) or not sent at all. There is no consent or verification step.

### Additions to `state`
```json
"profile": { "source": "attempt", "url": "https://www.attemptpl.com/athletes/example-slug",
             "confidence": "high",
             "meets": 12, "lastMeet": {"date": "2026-03-14", "name": "Spring Open"},
             "best": {"squat": 200, "bench": 130, "dead": 240, "total": 560} },
"ifSuccessful": { "place": 3, "from": 7 },
"pr": { "lift":  {"by": 7.5,  "from": 200, "to": 207.5},
        "total": {"by": 12.5, "from": 560, "to": 572.5} },
"cardSeconds": 8,
"prsToday": { "count": 14, "lifters": 9, "of": 74,
              "rows": [ {"id": "l4", "name": "Elias Brandt", "class": "Men's Raw Collegiate 82.5 kg",
                         "what": "squat", "by": 7.5, "to": 207.5} ] },
"bestLifters": [ { "group": "Men", "formula": "DOTS",
                   "rows": [ {"id": "l4", "name": "Elias Brandt", "team": "Riverside Strength",
                              "class": "Men's Raw Collegiate 82.5 kg", "bodyweight": 81.9,
                              "total": 560, "score": 381.42, "place": 1, "current": false} ] } ]
```
- `profile`: the CURRENT lifter's competition record before today, sent only when history is shown
  for that lifter. `confidence` is `"high"`, `"medium"`, `"low"` or `"confirmed"` (the operator
  forced it on). `best` values are `null` when the archive has none; `meets` is 0 for a first-timer.
- `ifSuccessful`: `place` is the lifter's place in their class if the attempt on the bar is good;
  `from` is their place now. Both come from the meet itself, so this is sent for EVERY lifter, with
  or without history. `from` is `null` when the lifter has no place yet.
- `pr`: what the attempt on the bar would be if it is good. `lift` is a personal record in that
  lift: `from` the previous competition best on record, `to` the weight on the bar, `by` the
  difference. `total` is a total record: `from` the previous best total on record, `to` the total
  the lifter would then have (best good lifts today plus this attempt), `by` the difference. Each is
  `null` when it would not be a record. The field is absent without a shown profile, and both are
  `null` for a first-timer.
- `last.pr` (inside `last`): the same shape, when the decided attempt was GOOD and set a record on
  record; absent otherwise. Packs show "New PR" only from this field.
- `cardSeconds`: when greater than 0 and `profile` is present, the pack may show a lifter card
  (previous bests, meets on record, last meet) for that many seconds when a new lifter is called.
  0 or absent: no card.
- `prsToday`: personal records on record set today, across the whole meet, newest first, at most
  12 rows. `what` is `"squat"`, `"bench"`, `"dead"` or `"total"`. `count` is records, `lifters` the
  number of lifters who set at least one, `of` the lifters who have lifted. Absent until the first.
- `bestLifters`: best-lifter standings across weight classes by formula (`"DOTS"` or `"IPF GL"`),
  one entry per group (the app groups by sex). Only lifters with a total and a body weight. At most
  10 rows a group. This uses today's lifting only, so it does not depend on history.
- A federation, state or national record attempt keeps using `flags.record`, which outranks `pr`
  when a pack has room for one tag only.
- **Confidence is never shown to viewers.** `profile.confidence` exists for the operator's app and the
  commentator page only. A theme pack must not display it, hint at it, or style anything by it.
- Credit: any surface that shows `profile` data carries "Lifter history: attemptpl.com" somewhere
  small. The commentator page also shows the OpenPowerlifting credit line.

## Referee cards and no-lift reasons (decided 2026-11-22)
When a referee turns a lift down they also show one or more cards: red, blue or yellow. Each colour
stands for a group of faults that differs by lift. LiftingCast records the cards per referee (in the
recorded Texas meet every one of 782 red lights carried a card, and 21 carried two colours).

Additions, both optional. `state.decision` describes the attempt whose lights are on the bar (it is
present exactly while `lights` is set); `last.decision` describes the attempt in `last`, for replays.
```json
"decision": {
  "result": "bad",
  "refs": [ {"pos": "left",  "good": false, "cards": ["yellow"]},
            {"pos": "head",  "good": true,  "cards": []},
            {"pos": "right", "good": false, "cards": ["red", "blue"]} ],
  "reasons": [ {"card": "red",    "refs": ["right"], "label": "Depth",
                "detail": "Hip crease not below the top of the knee."},
               {"card": "blue",   "refs": ["right"], "label": "Lockout",
                "detail": "Not upright with the knees locked at the start or the finish."},
               {"card": "yellow", "refs": ["left"],  "label": "Technical fault",
                "detail": "Foot movement, a missed signal, a double bounce, spotter contact or dumping the bar."} ]
}
```
- `refs` is always left, head, right in that order. `cards` lists the colours that referee showed
  (`"red"`, `"blue"`, `"yellow"`), empty for a white light or when none was recorded.
- `reasons` has one entry per colour shown by anyone, in the order red, blue, yellow, with the
  referees who showed it. `label` is short (at most 28 characters) and is what a pack prints;
  `detail` is a sentence for commentators. Both come from the app's own table for the lift and the
  federation, which the operator can edit, so packs never hard-code rule text. `reasons` is empty
  for a good lift even if a minority referee showed a card: that referee's card still appears in
  `refs`, and a pack may show it as a dissent.
- A card colour never changes the result; `lights` and `result` stay the source of truth.
- Packs must not copy another broadcast's presentation of this.

## What packs must also do (found on real data)
- With no current lifter, show no lifter bar at all (never sample data, never the previous lifter).
- `countdown` with `seconds: null`: hide the timer on Starting soon, Break and Coming up.
- `graphics` with `visible: false`: fade out (opacity transition of about 0.45 s), fade back in.
- Show nothing in the clock cell when `clock` is null (not "1:00").
- Escape names and team names before putting them into HTML.

## Display revisions (decided 2026-11-22, second round)

### "If successful": no place for a lifter with no rival
`ifSuccessful` is `null` when the lifter cannot finish anywhere but first: they are the only lifter
in their ranking group, or every other lifter in it is out (withdrawn, or bombed out of a lift). A
place that cannot change is not news. Packs then show only the personal-record lines of the "If
successful" panel, and no panel at all when there are none.

### Sponsor logos
The `sponsors` message may carry logos:
```json
{"type": "sponsors", "names": ["Acme Barbell", "Bolt Chalk"], "logos": ["/sponsor-logo/3fa9c1.png", null]}
```
- `logos` has one entry per name: a path on the overlay's own server, or `null` for a sponsor with
  no logo yet. An app that sends no `logos` means none have one.
- Logo files are PNG images with a transparent background, uploaded by the operator. The pack
  draws every logo in solid white (for example `filter: brightness(0) invert(1)`), so the artwork's
  own colours never show. The app warns the operator about an image with no transparency, since it
  would become a white block.
- The development pack at the time shows one sponsor at a time at the top right, with no caption (the
  "Sponsored by:" line was dropped 2026-11-22), changing every 10 seconds; a sponsor without a logo is shown as its name in text. An empty
  list shows nothing.

### Referee cards, shown quietly
No new data. The pack draws, under each RED light only, three short dashes in the fixed order red,
blue, yellow: a dash takes its card's colour when that referee showed that card, and is a dark grey
just lighter than the background when not. No-lift reasons are rows of: a thin strip in the card's
colour on the left edge, the label, then three small boxes L, C, R (left, centre, right referee),
filled white for each referee who showed that card.

### On-deck card
The on-deck (and in-the-hole) card sits under the meet title at the top left, the same width as
it. It drops out from under the title with an eased motion when shown and slides back when hidden.
It is hidden while the lifter's clock is on screen.
