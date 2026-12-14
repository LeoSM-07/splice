# Changelog

What changed in each Splice release, newest first. This file is the source of truth for the
in-app "What's new" sheet and, at release time, the GitHub release notes: add a `## X.Y.Z`
heading (optionally with a date) and a `- ` bullet for each user-facing change.

## 0.5.2 — 2026-12-14

- Pressing Escape in the player now closes the player instead of the page underneath; if the chapters list is open, Escape closes it first.
- The macOS download is now a branded DMG with a drag-to-Applications layout.
- The web version has Splice favicons and share artwork, and shows the Splice app icon while it loads.

## 0.5.1 — 2026-12-14

- Filters on Movies and Shows: genre, decade, rating, length, quality, watched, favorites and studio (plus status for shows), with sorting and a grid that animates as you filter.
- New Labs page in Settings for experimental features you can switch on:
  - Skip intros, recaps and credits, and start the next episode when the credits roll.
  - Smart downloads: keep the next few episodes of shows you're watching, delete watched ones, and fill a size you choose for travel.
  - Remember your audio language, subtitles and speed for every episode of a show.
  - Thumbnail previews while scrubbing, and chapters you can see and jump between.
  - Dialogue boost and night mode.
- Splice now keeps your screen on while a video is playing, and lets it sleep again when you pause.
- Playback shows up in macOS Now Playing with artwork, and your media keys, AirPods and Control Center controls work.
- Search results are ranked by how well the title matches, and Enter opens the best match instead of the first movie.
- Overviews on detail pages and the text in dialogs can be selected and copied. Long overviews have a Show more button.
- Third-party notices now include the full licence texts for everything Splice ships, and the notices and MIT licence travel with the app.
- Settings' cards and dividers have a tidier look.

## 0.4.1 — 2026-12-14

- Fixed automatic updates failing with "the update didn't pass Gatekeeper". Install this version once from the DMG; updates install on their own from here on.
- The web version now explains when your browser is too old to run Splice, instead of showing an error.

## 0.4.0 — 2026-12-14

- New Settings (⌘,) with an About page and an Accounts page that manages your servers and the people signed in to them in one place. "Manage servers" now opens it.
- A ⋯ button on detail pages: mark as watched, add to favorites, reset progress and more without leaving the page.
- Subtitles now play directly on your Mac instead of being burned into the video by your server, so picking a subtitle no longer forces a transcode.
- Press C in the player to turn subtitles on or off.
- Hover the Transcoding badge to see what your server is converting and why.
- Images load much faster: what's on screen comes first, and each poster appears as soon as it's ready.
- Detail-page backdrops are framed higher, so faces aren't cut off.
- Menus have a new, clearer look.
- The speed indicator always shows a decimal (1.0×, 1.5×), so it no longer jumps around.
- Developer Tools in the command palette (⌘K), with Refresh and Clear Cache.
- The web version can now play video.
- Splice is now released under the MIT License.

## 0.3.0 — 2026-12-13

- Downloads disappear from the app when their files are deleted or moved in Finder.
- Going back from a scrolled-down detail page no longer flies the poster in from off-screen.
- A speed indicator appears when you press S, D or R in the player.
- The seek bar now shows how much of the video is buffered.
- Next Up no longer repeats episodes that are already in Continue Watching.
- The selected season stands out more in the season picker.
- Updates now install and restart the app automatically.
- Splice is now signed and notarized by Apple.

## 0.2.1 — 2026-12-13

- Fixed a detail-page poster that could be left hanging off-screen when going back mid-animation.

## 0.2.0 — 2026-12-13

- Splice is now available in the browser: browse and sign in from the web (no video yet).
- Detail-page posters no longer retarget a handover that is still in flight.
