# Changelog

What changed in each Splice release, newest first. This file is the source of truth for the
in-app "What's new" sheet and, at release time, the GitHub release notes: add a `## X.Y.Z`
heading (optionally with a date) and a `- ` bullet for each user-facing change.

## 0.8.4 — 2026-12-28

### Improvements

- Playback choices remembered for each show by default

### Fixes

- Fixed getting stuck in full screen
- Fixed cursor staying visible after switching desktops

## 0.8.3 — 2026-12-27

### New features

- Episode synopsis in Up Next

### Fixes

- Fixed distorted video after skipping
- Fixed pause when turning on subtitles
- Fixed keyboard shortcuts after clicking a slider

## 0.8.2 — 2026-12-21

### Improvements

- Smoother browsing

### Fixes

- Fixed missing animation when sorting and filtering
- Fixed animations running at 60 fps on the laptop display with an external monitor

## 0.8.1 — 2026-12-21

### New features

- Performance monitor in Developer Tools

### Improvements

- Smoother browsing on 120 Hz displays
- Smoother card-to-detail animation

### Fixes

- Fixed a thin line under the detail page header while scrolling

## 0.8.0 — 2026-12-18

### New features

- Watch Together: start or join a watch party from the player and watch in sync with others on your server.
- Select multiple items with ⌘-click, Shift-click and ⌘A, then right-click to act on all of them at once.
- Person pages: click anyone in Cast & Crew to see their biography and filmography.
- Genre and studio pages: click a genre or studio on any title to browse everything in it.
- Admins can refresh, identify and edit metadata from the right-click menu (Server administration lab).
- The web app now updates itself after a release.

### Improvements

- Cast & Crew now sits above More Like This.

## 0.7.1 — 2026-12-17

### Improvements

- When the window is too narrow for the navigation tabs and search field to fit side by side, the search field now smoothly collapses to a search icon and expands back to the full field once there's room.

### Fixes

- Focus rings now follow the shape of each control, so rounded buttons, filter chips and rows get rounded outlines, and the avatar gets a circular one.

## 0.7.0 — 2026-12-15

### New features

- Server administration for Jellyfin admins: Settings now has pages for Overview, General, Users, Libraries, Playback & Transcoding, Devices & Activity, Plugins, Scheduled Tasks, Networking, API Keys, Backups, Logs and Live TV & DVR. It's a Lab, on by default for admins, and can be turned off.
- Optional automatic updates, off by default. Turn on Update automatically in Settings › Updates and Splice downloads updates in the background and installs them the next time it opens. When one is ready, a small notice offers to restart once you're done watching.
- Recaps & previews is now a Playback setting: Off, Show Skip button or Auto-skip. The Skip button hides after five seconds if you'd rather watch.
- Watch stats is now a Profile setting, off by default. See hours watched, top shows and genres, and your longest binge. Requires the Playback Reporting plugin on your server.
- The Up Next card is now a Playback setting, on by default.
- Picture in Picture is now a standard feature.

### Improvements

- Downloading a subtitle now turns it on right away, and subtitle menus show clean track names.
- Pickers in Settings fit their contents and animate smoothly, and admin pages slide when you switch tabs.
- The update notice is more compact.
- Pages you've visited open instantly, with no loading screen. New pages show their layout straight away while content loads.
- The web app loads faster, and refreshes are instant.

### Fixes

- Fixed cut-off preview thumbnails when scrubbing near the end of an episode.
- Fixed focus outlines being cut off at the edges of lists.

## 0.6.0 — 2026-12-15

### New features

- New Settings (⌘,) with a sidebar: Profile, Accounts & Servers, Playback, Subtitles & Audio, Downloads, Storage & Cache, Updates, Labs and About, with grouped cards and a cleaner layout. Adding a server slides into place, and the Profile card no longer shows a redundant Current badge.
- The Labs features you used before are now ordinary settings in Playback and Subtitles & Audio: skip intros and credits, scrub previews and chapters, audio modes, and per-show choices. Any Labs switches you already turned on carry over.
- Sleep timer is now a normal Playback setting. Turn it on, then choose a duration from the player's settings menu; playback fades out and pauses when the timer runs out.
- Saved shows in Subtitles & Audio are now a named list behind a Show/Hide button, with a Forget all action. Saving a show's choices no longer shows a toast, and resetting this show also resets its remembered speed.
- Playback info in ⌘K › Developer Tools shows live player stats, including the play method, resolution, codecs, bitrates, dropped frames, buffering, and whether the display is actually showing HDR.
- HDR video now plays in HDR on Macs with an HDR-capable display. SDR videos and SDR displays are unchanged.
- Downloaded items can generate scrub thumbnails on your Mac, so previews work offline even when your server has no trickplay images.

### Improvements

- The player's settings menu is grouped into Audio, Subtitles and Other submenus.
- Double-click the video to toggle full screen without pausing first.
- Your volume and mute setting is remembered between player sessions.
- When an episode ends, the next queued episode now starts automatically if your server has next-episode autoplay on, even when there are no credits markers.
- Skip intros and credits now work with the Intro Skipper plugin. Playback and Labs warn you right inside the setting with an Install guide link when your Jellyfin server has no skip markers, trickplay images or subtitle search set up, and pressing Return skips an active prompt or plays the next episode when a countdown card is showing.
- Visual polish: menus have an OpenCode-style look with crisper text, borders are softer, selected pills and dividers are clearer, colours are tuned so text stays sharp and HDR video is unaffected, the video no longer shows a hover tooltip, and the library header stays in place while grids load.
- Smart Downloads has a new settings popover on the Downloads page instead of the banner and Manage menu, "Fill for travel…" is now "Download for a trip…", and show pages have an Auto-download button.

### Accessibility

- Keyboard navigation works across Splice: Tab reaches every control even with macOS Keyboard navigation off, Return activates focused controls, sliders work with arrow keys, and focus returns where you were on detail pages, Settings and the player. Focus rings appear only when using the keyboard.
- VoiceOver and screen readers now announce menus, dialogs, filters, Settings and the player properly, including toasts on iOS. Splice also respects Reduce Motion for its own animations, and faint secondary text is easier to read.

### New Labs Features

- Up Next card. When an episode reaches its credits, a small Up Next card shows the next episode with a countdown, Play now and Keep watching.
- Picture in Picture. Pop the video into a floating window and keep browsing or use other apps while it plays.
- Watch stats. A page in Settings shows hours watched, top shows and genres, and your longest binge for this week, month or year.
- Subtitle search. Search online subtitle providers from the player's Subtitles menu and add a subtitle without leaving playback.
- Skip recaps and previews. Splice auto-skips "Previously on…" recaps after a short countdown and offers a Skip button for next-episode previews; cancel once to stop auto-skipping recaps for that show. The Labs page warns when your server has no recap or preview segments.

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
