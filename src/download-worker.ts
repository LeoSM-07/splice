// Entry Worker for the Splice web app.
//
// Serves the static site through the ASSETS binding exactly as before, and intercepts only
// /download: it resolves the latest release's macOS DMG from latest.json and redirects to it.
//
// The resolved redirect is cached in Cloudflare's Cache API under a fixed URL so most requests
// never touch GitHub. The cached entry is purged by .github/workflows/release.yml after a new
// stable release is published and marked latest. Client-facing responses are never cached so a
// purge takes effect immediately.

interface Env {
	ASSETS: {
		fetch(request: Request): Promise<Response>;
	};
}

const MANIFEST_URL =
	"https://github.com/LeoSM-07/splice/releases/latest/download/latest.json";
// Keep in sync with the purge step in .github/workflows/release.yml.
const CACHE_KEY_URL = "https://splice.leomindlin.com/__splice_download_cache";
const CACHE_TTL_SECONDS = 31536000; // one year; release.yml purges it on each stable release
const NO_STORE = "no-store, max-age=0";

async function resolveDmgUrl(): Promise<
	{ ok: true; url: string } | { ok: false; reason: string }
> {
	let response: Response;
	try {
		response = await fetch(MANIFEST_URL, {
			cache: "no-store",
			headers: { Accept: "application/json" },
			signal: AbortSignal.timeout(10000),
		});
	} catch (error) {
		return { ok: false, reason: `manifest fetch failed: ${String(error)}` };
	}
	if (!response.ok) {
		return {
			ok: false,
			reason: `manifest fetch returned HTTP ${response.status}`,
		};
	}
	let manifest: unknown;
	try {
		manifest = await response.json();
	} catch (error) {
		return { ok: false, reason: `manifest is not valid JSON: ${String(error)}` };
	}
	const dmgUrl = (manifest as {
		targets?: Record<string, { dmg_url?: unknown }>;
	})?.targets?.["macos-arm64"]?.dmg_url;
	if (typeof dmgUrl !== "string" || dmgUrl.length === 0) {
		return {
			ok: false,
			reason: "latest release manifest has no targets[\"macos-arm64\"].dmg_url",
		};
	}
	if (!isAllowedDmgUrl(dmgUrl)) {
		return { ok: false, reason: `refusing unexpected dmg_url: ${dmgUrl}` };
	}
	return { ok: true, url: dmgUrl };
}

function isAllowedDmgUrl(value: string): boolean {
	try {
		const url = new URL(value);
		return (
			url.protocol === "https:" &&
			url.hostname === "github.com" &&
			url.pathname.startsWith("/LeoSM-07/splice/releases/download/")
		);
	} catch {
		return false;
	}
}

function errorResponse(message: string): Response {
	return new Response(message + "\n", {
		status: 503,
		headers: {
			"Content-Type": "text/plain; charset=utf-8",
			"Cache-Control": NO_STORE,
			"Retry-After": "60",
		},
	});
}

function redirectResponse(dmgUrl: string, method: string): Response {
	return new Response(method === "HEAD" ? null : `Redirecting to ${dmgUrl}\n`, {
		status: 302,
		headers: {
			Location: dmgUrl,
			"Content-Type": "text/plain; charset=utf-8",
			"Cache-Control": NO_STORE,
		},
	});
}

export default {
	async fetch(request: Request, env: Env): Promise<Response> {
		const url = new URL(request.url);
		if (url.pathname !== "/download") {
			return env.ASSETS.fetch(request);
		}
		if (request.method !== "GET" && request.method !== "HEAD") {
			return new Response("Method Not Allowed\n", {
				status: 405,
				headers: {
					Allow: "GET, HEAD",
					"Content-Type": "text/plain; charset=utf-8",
					"Cache-Control": NO_STORE,
				},
			});
		}

		const cache = caches.default;
		const cacheKey = new Request(CACHE_KEY_URL);
		let dmgUrl: string | null = null;
		try {
			const cached = await cache.match(cacheKey);
			const location = cached?.headers.get("Location");
			if (location && isAllowedDmgUrl(location)) {
				dmgUrl = location;
			} else if (cached) {
				await cache.delete(cacheKey);
			}
		} catch (error) {
			console.error("download cache lookup failed", error);
		}

		if (!dmgUrl) {
			const resolved = await resolveDmgUrl();
			if (!resolved.ok) {
				console.error("download manifest lookup failed", resolved.reason);
				return errorResponse("Splice for macOS is temporarily unavailable. Please try again shortly.");
			}
			dmgUrl = resolved.url;
			try {
				await cache.put(
					cacheKey,
					new Response(null, {
						status: 200,
						headers: {
							Location: dmgUrl,
							"Content-Type": "text/plain; charset=utf-8",
							"Cache-Control": `public, max-age=${CACHE_TTL_SECONDS}`,
						},
					}),
				);
			} catch (error) {
				console.error("download cache store failed", error);
			}
		}

		return redirectResponse(dmgUrl, request.method);
	},
};
