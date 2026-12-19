import { defineConfig } from "cf/config";

export default defineConfig({
	worker: {
		name: "splice-web",
		compatibilityDate: "2026-12-01",
		entrypoint: "./src/download-worker.ts",
		// The entry Worker forwards every non-/download request to the static assets binding.
		env: {
			ASSETS: { type: "assets" },
		},
		assets: {
			notFoundHandling: "single-page-application",
			// Only /download runs the Worker; every other request is served from static assets
			// (with SPA fallback) without invoking it.
			runWorkerFirst: ["/download"],
		},
		domains: [
			"splice.leomindlin.com",
		],
	},
});
