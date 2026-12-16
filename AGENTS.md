## Browser automation and Chrome temp clones (macOS)

On this Mac mini, Google Chrome's MacAppCodeSignClone feature copies the app bundle (~1.5 GB per launch) into `$(getconf DARWIN_USER_TEMP_DIR)/../X/com.google.Chrome.code_sign_clone/`. Killed Chrome leaves clones behind, so:

- Don't launch Chrome/Chromium via automation on this machine unless necessary. Prefer headless and reuse a single session.
- When you do launch it, add `--disable-features=MacAppCodeSignClone` where the tool allows launch args (in Playwright: `launchOptions.args`); Playwright's Firefox/WebKit builds don't create clones.
- Always close the browser cleanly (`browser.close()`), never kill Chrome.
- Never leave headless Chrome processes running when done.
- When done, check for and delete leftover Chrome temp clones: `~/.local/share/opencode/files/scripts/chrome-clone-cleanup.sh --dry-run`, then run without `--dry-run` if needed. A per-user LaunchAgent (`local.chrome-clone-cleanup`, hourly) also removes clones older than 1 hour that no process has open.
