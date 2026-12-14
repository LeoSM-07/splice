# Changelog

What changed in each Splice release, newest first. This file is the source of truth for the
in-app "What's new" sheet and, at release time, the GitHub release notes: add a `## X.Y.Z`
heading (optionally with a date) and a `- ` bullet for each user-facing change.

## Unreleased

- Movies and Shows have a filter bar (genre, decade, rating, length, quality, watched, favourites, studio and show status) with sorting and animated grid updates.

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
