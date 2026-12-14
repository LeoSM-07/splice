import { defineConfig } from "cf/config";

export default defineConfig({
	worker: {
		name: "splice-web",
		compatibilityDate: "2026-12-01",
		assets: {
			notFoundHandling: "single-page-application",
		},
		domains: [
			"splice.leomindlin.xyz",
		],
	},
});
