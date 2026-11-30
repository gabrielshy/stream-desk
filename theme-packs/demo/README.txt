Stream Desk demo theme pack
===========================

What it is
  An unbranded theme pack for showing Stream Desk to other meets. It has no club,
  venue, sponsor or producer marks. The title in the top left and on the full-screen
  scenes is the meet's name, so the same pack works for any meet.

What is in this zip
  theme.json             Pack id, name, scene list, colours, fonts, sponsors, replay
                         windows and transition timings
  overlay/index.html     The overlay. One page, every scene inside it
  assets/safe-slate.png  Still image used by Panic (1920 x 1080)
  fonts/                 Font files so the overlay works offline (see fonts/README.txt)
  sponsors/              Sponsor logos go here

Where the title comes from
  Stream Desk sends the meet's name to the overlay. With a LiftingCast meet connected
  it is that meet's name. Without one it is the pack's name in theme.json, "Demo meet".
  The overlay shows it in capitals. A long name gets smaller to fit. With no name at all
  the overlay shows "MEET NAME".

The accent colour
  One accent colour, deep blue #1F4FBF, fills headers, the highlighted row, the scene
  change and the replay wipe. A lighter tone of the same blue, #4F7DF0, is used where
  the accent is type or a thin line on black. Change them in overlay/index.html, in the
  first ":root" block: --tv-accent and --tv-accent-text (and --tv-accent-deep, a darker
  partner). Keep --tv-accent-text light enough to read on black. The colours under "colors"
  in theme.json are only a record of the palette; the app does not read them.
  Red, green and amber are not the accent. They mean no lift, good lift, the clock
  running out, a record attempt and the LIVE dot, and stay as they are.

Using it with Stream Desk
  Upload this zip on the Meet setup tab. The app serves overlay/index.html to OBS at
  http://127.0.0.1:4777/overlay/index.html#obs and pushes live data to it.
  To preview it without the app, open overlay/index.html in a browser: sample lifters
  and buttons run a lift.

Notes
  Sponsor names are placeholders ("Title Sponsor" and so on).
  Lifter history on the lifter card and the PR lists comes from attemptpl.com, which
  the overlay credits in small type.
