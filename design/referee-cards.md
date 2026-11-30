# Referee cards: what each colour means, and the labels Stream Desk shows

Checked on 2026-11-22 against the federations' own rulebook PDFs.

- **USA Powerlifting Rulebook, version 2026.2** (updated 2026-02-09, in effect 2026-01-01):
  sections 2.10.2.1 to 2.10.2.3, 4.2.1, 4.4.1, 4.6.1 and Appendix A.
  https://www.usapowerlifting.com/assets/general/PDFs/USAPL-Rulebook-v2026.2.pdf
- **2026 IPF Technical Rulebook** (effective 2026-03-01, v3): section 2.9 and sections 4.1.1, 4.2.1, 4.3.1.

Check for a newer USAPL version before a meet: the rulebook can change during the year.

## What the software knows

LiftingCast records, for each referee, a white or red light and which card colours they showed. It
does not record which numbered cause the referee meant. So a label may only say what the COLOUR
means for that lift. Where a colour covers several unrelated causes, the label has to stay general.

A referee can show more than one colour (seen 21 times in 782 red lights at a recorded meet).

## USA Powerlifting: causes per card

| Lift | Card | Causes in the rulebook |
|---|---|---|
| Squat | Red | Depth: the top of the legs at the hip joint not lower than the top of the knees |
| Squat | Blue | Not upright with knees locked at the start or the finish; double bounce or more than one recovery attempt at the bottom; any downward movement of the whole bar during the ascent |
| Squat | Yellow | Foot movement; not observing the chief referee's signals; spotter contact that helps; elbows or arms on the legs that helps; dropping or dumping the bar; not meeting the general description of the lift; an obvious failure to complete the lift |
| Bench | Red | Bar not lowered to the chest or abdominal area, or touching the belt |
| Bench | Blue | Any downward movement of the whole bar during the press; not pressed to straight arms with elbows locked at the start and the finish |
| Bench | Yellow | Heaving or sinking the bar; not observing signals; change of position (shoulders, buttocks, hands, feet); spotter contact; feet touching the bench or its supports; deliberate contact with the rack; dropping or dumping; not meeting the general description; an obvious failure to complete the lift |
| Deadlift | Red | Knees not locked straight at the finish; not standing erect with the shoulders back |
| Deadlift | Blue | Any downward movement of the whole bar before the final position; supporting the bar on the thighs |
| Deadlift | Yellow | Lowering before the signal; returning the bar without control of both hands; slamming or pushing the bar down; foot movement; spotter contact that helps; not meeting the general description; an obvious failure to complete the lift |

A lift the lifter simply cannot finish is a yellow card under USAPL ("an obvious failure to complete
the lift"). That is why most bench no-lifts at a real meet are yellow.

## Default labels for a USA Powerlifting meet

The operator can edit every one of these in the app. `label` is printed on the stream (28 characters
at most). `detail` is for commentators.

| Lift | Card | Label | Detail |
|---|---|---|---|
| Squat | Red | Depth | The hip crease did not go below the top of the knees. |
| Squat | Blue | Lockout, bounce or bar dip | Knees not locked at the start or finish, a double bounce or second recovery attempt, or the bar dipping on the way up. |
| Squat | Yellow | Failed or technical fault | Yellow covers a lift that was not completed, foot movement, a missed signal, spotter contact, or a dropped bar. |
| Bench | Red | Bar not to chest | The bar was not lowered to the chest or abdomen, or it touched the belt. |
| Bench | Blue | Bar dip or lockout | The bar dipped during the press, or the elbows were not locked at the start or finish. |
| Bench | Yellow | Failed or technical fault | Yellow covers a press that was not completed, heaving, a change of position, a missed signal, foot or spotter contact, or a dropped bar. |
| Deadlift | Red | Lockout | The knees were not locked or the shoulders were not back at the finish. |
| Deadlift | Blue | Bar dip or hitching | The bar dipped before the finish, or was supported on the thighs. |
| Deadlift | Yellow | Failed or technical fault | Yellow covers a pull that was not completed, lowering before the signal, losing control on the way down, or foot movement. |

Do not label yellow "Incomplete lift". That phrase is the IPF's, and yellow also covers faults on a
lift that was completed.

## IPF differences (for a future IPF-rules meet)

- Bench red also covers: elbows not lowered level with or below the shoulder joints.
- Bench blue also covers: arms not locked before the start command.
- Bench yellow also covers: upper-body thrust to start the press, and raising the head.
- Squat blue: same ideas, worded as one item.
- Deadlift yellow lacks the slamming and spotter-contact items.
- The IPF uses the phrase "Incomplete lift" as the last yellow item for all three lifts.

Suggested IPF label changes: bench red "Bar or elbow depth", bench blue "Bar dip or lockout" (unchanged).

## What not to claim on air

- USA Powerlifting's rulebook has no video or instant-replay review. A jury can overturn a decision
  only unanimously. Do not describe a replay as a review.
- A card colour is not a specific fault. "Depth" is safe for a squat red card because that card has
  one cause. Everything else is a group.
