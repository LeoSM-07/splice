# Labs

Experimental features live behind per-installation flags in `src/labs.rs` (`State::labs`, saved as `labs.json` beside `profiles.json` on desktop/iOS and `splice:labs` in `localStorage` on web). They default off; the UI hides labs whose `Lab::available()` is false.

- Add a lab: add a variant to `Lab`, append it to `Lab::ALL`, give it an `id` (stable persisted key), `title`, `description`, an `available()` arm (false on platforms where it can't work), and gate feature code with `labs::enabled(&s, Lab::X)`.
- API: `Lab::ALL`, `id()`, `title()`, `description()`, `available()`, `labs::enabled(&State, Lab)`, `labs::set(&mut State, Lab, bool)` (persists), plus `State` field `labs` loaded at startup.
- Env override for headless scenes/tests: `SPLICE_LABS=all` or `SPLICE_LABS=skip-segments,trickplay` forces those labs on regardless of saved flags.
