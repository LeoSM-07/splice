# Labs

Experimental features live behind per-installation flags in `src/labs.rs` (`State::labs`, saved as `labs.json` beside `profiles.json` on desktop/iOS and `splice:labs` in `localStorage` on web). They default off; the UI hides labs whose `Lab::available()` is false.

- Add a lab: add a variant to `Lab`, append it to `Lab::ALL`, give it an `id` (stable persisted key), `title`, `description`, an `available()` arm (false on platforms where it can't work), and gate feature code with `labs::enabled(&s, Lab::X)`.
- API: `Lab::ALL`, `id()`, `title()`, `description()`, `available()`, `labs::enabled(&State, Lab)`, `labs::set(&mut State, Lab, bool)` (persists), plus `State` field `labs` loaded at startup.
- Env override for headless scenes/tests: `SPLICE_LABS=all` or `SPLICE_LABS=smart-downloads,skip-recaps-previews,watch-stats` forces those labs on regardless of saved flags.
- Remaining labs: Smart downloads (desktop, including travel mode); Skip recaps and previews (desktop + web; Jellyfin media segments Recap/Preview from 10.10+ or Intro Skipper, per-show auto-skip countdown with Cancel remembered in `series_prefs`); Watch stats (desktop + web).
- Promoted labs: Skip intros and credits, Scrub previews and chapters, Remember choices per show, Audio modes and Sleep timer are ordinary settings now (Playback, Subtitles & Audio). The Sleep timer setting defaults on regardless of the old lab value; its old `sleep-timer` id is ignored in `labs.json`. Their old `labs.json` ids (`skip-segments`, `trickplay`, `series-choices`, `audio-modes`) are kept harmlessly, and the new preferences read the old flag once on first launch (`labs::legacy_on`) so anyone who had a lab enabled keeps it enabled. `SPLICE_LABS=all` still forces the promoted preference fallbacks for headless scenes.
