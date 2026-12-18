#!/usr/bin/env python3
"""A tiny fake Jellyfin server for the web MVP and the iOS app: just enough endpoints and sample
data to sign in, browse Home, Movies/Shows, open a detail page, search, and play a test clip.

    python3 scripts/dev-jellyfin.py --port 18097 [--media DIR] [--bind 0.0.0.0]

Then in the app enter http://127.0.0.1:18097 and sign in with any username and password. Images
are a tiny placeholder; posters fall back to the app's BlurHash/grey placeholders. For image-load
testing (`--slow KBPS`, `--image-delay MS`, `--real-images`) it instead generates deterministic
coloured PNGs sized to the client's `fillWidth`/`fillHeight`, with an optional global bandwidth
cap and per-request latency, so prioritisation and progressive reveal are visible. Not a Jellyfin
implementation: it answers only the routes the clients use.

Playback: with ffmpeg on PATH, the first start generates a five-minute test clip (a seconds
counter and a beeping tone, H.264/AAC in MP4) and an HLS copy of it with a WebVTT subtitle
rendition, under --media (default ~/Library/Caches/splice-dev-jellyfin). Every movie and episode
plays that clip (except The Zone of Interest, whose stream 404s). `PlaybackInfo` reads the client's DeviceProfile: the MP4 items direct play
(`/Videos/{id}/stream[.mp4]?static=true`, with HTTP ranges); the "MKV" ones (Blade Runner 2049
and every Andor episode) direct play only when the profile lists mkv (the desktop's mpv), and
otherwise get a `TranscodingUrl` to the HLS copy, as a real server's remux would. Playing /
Progress / Stopped reports are logged and move the items' resume points, so Continue Watching
and the progress bars follow along. Subtitle streams follow the client's `SubtitleProfiles` like
Jellyfin's `StreamBuilder.GetSubtitleProfile` (Embed when the file carries it, External with a
`DeliveryUrl` when the server can extract/serve it, Encode otherwise); "Subtitle Test" (m13)
has embedded ASS + PGS and an external SRT, and a bitrate cap transcodes it.
"""
import argparse
import base64
import colorsys
import hashlib
import ipaddress
import json
import os
import random
import re
import shutil
import struct
import subprocess
import sys
import threading
import time
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlparse, parse_qs, unquote

# A 1×1 transparent PNG, sized by the client's layout anyway.
PNG = base64.b64decode(
    "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg=="
)

# Image test knobs, set from the command line.
IMAGE_DELAY_MS = 0
IMAGE_RATE_BPS = 0
IMAGE_REAL = False

# ── Generated test images and BlurHashes ─────────────────────────────────────────────

_B83 = "0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~"

def _b83(value, length):
    return "".join(_B83[(value // (83 ** (length - 1 - i))) % 83] for i in range(length))

def color_for(key):
    """A saturated colour derived deterministically from `key`."""
    h = hashlib.sha256(key.encode()).digest()
    hue = h[0] / 255.0
    sat = 0.45 + (h[1] / 255.0) * 0.4
    val = 0.5 + (h[2] / 255.0) * 0.4
    r, g, b = colorsys.hsv_to_rgb(hue, sat, val)
    return int(r * 255), int(g * 255), int(b * 255)

def blurhash_for(tag):
    """A 1×1 BlurHash encoding the solid average colour of the image with `tag`."""
    r, g, b = color_for(tag)
    return "00" + _b83((r << 16) | (g << 8) | b, 4)

def _png(width, height, data):
    def chunk(kind, payload):
        return struct.pack(">I", len(payload)) + kind + payload + struct.pack(">I", zlib.crc32(kind + payload) & 0xFFFFFFFF)
    raw = bytearray()
    stride = width * 3
    for y in range(height):
        raw.append(0)
        raw.extend(data[y * stride:(y + 1) * stride])
    ihdr = struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(bytes(raw), 3)) + chunk(b"IEND", b"")

_IMAGE_CACHE = {}
_IMAGE_LOCK = threading.Lock()


# ── Admin settings fixture state ───────────────────────────────────────────────────────────
# In-memory state for the Server · Admin pages. Every write mutates this and is logged in
# ADMIN_LOG so tests can assert the exact request bodies the client sent without touching a
# real Jellyfin server.

def _iso(days_ago=0, secs_ago=0):
    t = time.time() - days_ago * 86400 - secs_ago
    return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(t)) + "Z"

def _policy(admin=False):
    return {
        "IsAdministrator": admin, "IsHidden": False, "EnableCollectionManagement": admin,
        "EnableSubtitleManagement": admin, "EnableLyricManagement": False, "IsDisabled": False,
        "MaxParentalRating": None, "MaxParentalSubRating": None,
        "BlockedTags": [], "AllowedTags": [], "EnableUserPreferenceAccess": True,
        "AccessSchedules": [], "BlockUnratedItems": [], "EnableRemoteControlOfOtherUsers": True,
        "EnableSharedDeviceControl": True, "EnableRemoteAccess": True,
        "EnableLiveTvManagement": admin, "EnableLiveTvAccess": True, "EnableMediaPlayback": True,
        "EnableAudioPlaybackTranscoding": True, "EnableVideoPlaybackTranscoding": True,
        "EnablePlaybackRemuxing": True, "ForceRemoteSourceTranscoding": False,
        "EnableContentDeletion": admin, "EnableContentDeletionFromFolders": [],
        "EnableContentDownloading": True, "EnableSyncTranscoding": True,
        "EnableMediaConversion": True, "EnabledDevices": [], "EnableAllDevices": True,
        "EnabledChannels": [], "EnableAllChannels": True, "EnabledFolders": [],
        "EnableAllFolders": True, "InvalidLoginAttemptCount": 0,
        "LoginAttemptsBeforeLockout": -1, "MaxActiveSessions": 0,
        "EnablePublicSharing": True, "BlockedMediaFolders": [], "BlockedChannels": [],
        "RemoteClientBitrateLimit": 0, "AuthenticationProviderId": "DefaultAuth",
        "PasswordResetProviderId": "DefaultReset", "SyncPlayAccess": "CreateAndJoinGroups",
    }

def _user(uid, name, admin=False, hidden=False):
    return {
        "Name": name, "ServerId": "dev-server", "ServerName": "Splice Dev Server", "Id": uid,
        "PrimaryImageTag": None, "HasPassword": False, "HasConfiguredPassword": False,
        "HasConfiguredEasyPassword": False, "EnableAutoLogin": False,
        "LastLoginDate": _iso(0, 3600), "LastActivityDate": _iso(0, 120),
        "Configuration": {
            "PlayDefaultAudioTrack": True, "SubtitleLanguagePreference": "",
            "DisplayMissingEpisodes": False, "GroupedFolders": [], "SubtitleMode": "Default",
            "DisplayCollectionsView": False, "EnableLocalPassword": False,
            "OrderedViews": [], "LatestItemsExcludes": [], "MyMediaExcludes": [],
            "HidePlayedInLatest": True, "RememberAudioSelections": True,
            "RememberSubtitleSelections": True, "EnableNextEpisodeAutoPlay": True,
        },
        "Policy": _policy(admin),
    }

def _folder(name, item_id, kind, location, opt_over=None):
    opts = {
        "Enabled": True, "EnablePhotos": True, "EnableRealtimeMonitor": True,
        "EnableLUFSScan": True, "EnableChapterImageExtraction": False,
        "ExtractChapterImagesDuringLibraryScan": False, "EnableTrickplayImageExtraction": False,
        "ExtractTrickplayImagesDuringLibraryScan": False,
        "PathInfos": [{"Path": location}], "SaveLocalMetadata": False,
        "EnableInternetProviders": True, "EnableAutomaticSeriesGrouping": False,
        "EnableEmbeddedTitles": False, "EnableEmbeddedExtrasTitles": False,
        "EnableEmbeddedEpisodeInfos": False, "AutomaticRefreshIntervalDays": 0,
        "PreferredMetadataLanguage": "en", "MetadataCountryCode": "US",
        "SeasonZeroDisplayName": "Specials", "MetadataSavers": ["Nfo"],
        "DisabledLocalMetadataReaders": [], "LocalMetadataReaderOrder": ["Nfo"],
        "DisabledSubtitleFetchers": [], "SubtitleFetcherOrder": ["OpenSubtitles"],
        "DisabledMediaSegmentProviders": [], "MediaSegmentProviderOrder": ["Intro Skipper"],
        "SkipSubtitlesIfEmbeddedSubtitlesPresent": False,
        "SkipSubtitlesIfAudioTrackMatches": False, "SubtitleDownloadLanguages": ["en"],
        "RequirePerfectSubtitleMatch": True, "SaveSubtitlesWithMedia": True,
        "SaveLyricsWithMedia": False, "SaveTrickplayWithMedia": False,
        "DisabledLyricFetchers": [], "LyricFetcherOrder": [],
        "PreferNonstandardArtistsTag": False, "UseCustomTagDelimiters": False,
        "CustomTagDelimiters": ["/", "|", ";", "\\"], "DelimiterWhitelist": [],
        "AutomaticallyAddToCollection": False, "AllowEmbeddedSubtitles": "AllowAll",
        "TypeOptions": [{"Type": "Movie",
            "MetadataFetchers": ["TheMovieDb", "The Open Movie Database"],
            "MetadataFetcherOrder": ["TheMovieDb", "The Open Movie Database"],
            "ImageFetchers": ["TheMovieDb", "Embedded Image Extractor"],
            "ImageFetcherOrder": ["TheMovieDb", "Embedded Image Extractor"],
            "ImageOptions": []}],
    }
    if opt_over: opts.update(opt_over)
    return {"Name": name, "Locations": [location], "CollectionType": kind,
            "LibraryOptions": opts, "ItemId": item_id, "PrimaryImageItemId": item_id,
            "RefreshStatus": "Idle", "RefreshProgress": None}

def _task(tid, name, category, state="Idle", key=None, desc="", triggers=None, progress=None):
    return {
        "Name": name, "State": state, "Id": tid, "Key": key or tid,
        "Description": desc, "Category": category, "IsHidden": False,
        "CurrentProgressPercentage": progress,
        "LastExecutionResult": {
            "StartTimeUtc": _iso(1, 120), "EndTimeUtc": _iso(1, 8), "Status": "Completed",
            "Name": name, "Key": key or tid, "Id": tid,
        },
        "Triggers": triggers or [{"Type": "IntervalTrigger", "IntervalTicks": 864000000000}],
    }

ADMIN = {
    "config": {
        "ServerName": "Splice Dev Server", "UICulture": "en-US", "CachePath": "",
        "MetadataPath": "", "QuickConnectAvailable": True,
        "LibraryScanFanoutConcurrency": 0, "ParallelImageEncodingLimit": 0,
        "DisplaySpecialsWithinSeasons": True,
        "EnableGroupingMoviesIntoCollections": False,
        "EnableGroupingShowsIntoCollections": False, "EnableFolderView": False,
        "EnableExternalContentInSuggestions": True, "PreferredMetadataLanguage": "en",
        "MetadataCountryCode": "US", "ChapterImageResolution": "MatchSource",
        "DummyChapterDuration": 0, "MinResumePct": 5, "MaxResumePct": 90,
        "MinResumeDurationSeconds": 300, "MinAudiobookResume": 5, "MaxAudiobookResume": 5,
        "RemoteClientBitrateLimit": 0, "EnableSlowResponseWarning": True,
        "SlowResponseThresholdMs": 500, "LogFileRetentionDays": 3,
        "ActivityLogRetentionDays": 30,
        "TrickplayOptions": {"EnableHwAcceleration": True, "EnableHwEncoding": True,
            "EnableKeyFrameOnlyExtraction": True, "ScanBehavior": "NonBlocking",
            "ProcessPriority": "BelowNormal", "Interval": 10000, "WidthResolutions": [320],
            "TileWidth": 10, "TileHeight": 10, "Qscale": 4, "JpegQuality": 90,
            "ProcessThreads": 1},
    },
    "branding": {"SplashscreenEnabled": False, "CustomCss": "", "LoginDisclaimer": ""},
    "metadata": {"UseFileCreationTimeForDateAdded": False},
    "xbmc": {"UserId": "u1", "ReleaseDateFormat": "yyyy-MM-dd", "SaveImagePathsInNfo": True,
             "EnablePathSubstitution": True, "EnableExtraThumbsDuplication": False},
    "encoding": {
        "EncodingThreadCount": -1, "EnableFallbackFont": False, "EnableAudioVbr": False,
        "DownMixAudioBoost": 2, "DownMixStereoAlgorithm": "Dave750",
        "MaxMuxingQueueSize": 2048, "EnableThrottling": True, "ThrottleDelaySeconds": 180,
        "EnableSegmentDeletion": True, "SegmentKeepSeconds": 720,
        "HardwareAccelerationType": "videotoolbox",
        "EncoderAppPathDisplay": "/usr/bin/ffmpeg", "VaapiDevice": "/dev/dri/renderD128",
        "QsvDevice": "", "EnableTonemapping": True, "EnableVppTonemapping": False,
        "EnableVideoToolboxTonemapping": True, "TonemappingAlgorithm": "bt2390",
        "TonemappingMode": "auto", "TonemappingRange": "auto", "TonemappingDesat": 0,
        "TonemappingPeak": 100, "TonemappingParam": 0, "VppTonemappingBrightness": 16,
        "VppTonemappingContrast": 1, "H264Crf": 23, "H265Crf": 28, "EncoderPreset": "medium",
        "DeinterlaceDoubleRate": False, "DeinterlaceMethod": "yadif",
        "EnableEnhancedNvdecDecoder": True, "PreferSystemNativeHwDecoder": True,
        "EnableIntelLowPowerH264HwEncoder": False, "EnableIntelLowPowerHevcHwEncoder": False,
        "EnableHardwareEncoding": True, "AllowHevcEncoding": True, "AllowAv1Encoding": False,
        "EnableSubtitleExtraction": True, "HardwareDecodingCodecs": ["h264", "hevc", "vp9"],
        "AllowOnDemandMetadataBasedKeyframeExtractionForExtensions": ["mkv"],
    },
    "network": {
        "BaseUrl": "", "EnableHttps": False, "RequireHttps": False, "CertificatePath": "",
        "CertificatePassword": "", "InternalHttpPort": 18097, "InternalHttpsPort": 8920,
        "PublicHttpPort": 18097, "PublicHttpsPort": 8920, "AutoDiscovery": True,
        "EnableUPnP": False, "EnableIPv4": True, "EnableIPv6": False,
        "EnableRemoteAccess": True, "LocalNetworkSubnets": ["192.168.1.0/24"],
        "LocalNetworkAddresses": [], "KnownProxies": [], "IgnoreVirtualInterfaces": True,
        "VirtualInterfaceNames": ["veth"], "EnablePublishedServerUriByRequest": False,
        "PublishedServerUriBySubnet": [], "RemoteIPFilter": [],
        "IsRemoteIPFilterBlacklist": False,
    },
    "livetv": {
        "GuideDays": 3, "RecordingPath": "/srv/jellyfin/recordings",
        "MovieRecordingPath": "", "SeriesRecordingPath": "",
        "EnableRecordingSubfolders": False, "EnableOriginalAudioWithEncodedRecordings": False,
        "TunerHosts": [{"Id": "tuner-1", "Type": "hdhomerun", "Url": "http://192.168.1.50",
                        "DeviceId": "HDHR-1", "FriendlyName": "Living Room HDHomeRun",
                        "TunerCount": 2, "AllowHWTranscoding": True}],
        "ListingProviders": [{"Id": "prov-1", "Type": "xmltv", "Path": "http://example.invalid/guide.xml",
                              "Username": "", "Password": "", "ZipCode": "", "Country": "US"}],
        "MediaLocationsCreated": [], "PrePaddingSeconds": 30, "PostPaddingSeconds": 30,
        "RecordingPostProcessor": "", "RecordingPostProcessorArguments": "\"{path}\"",
        "SaveRecordingNFO": True, "SaveRecordingImages": True,
    },
    "info": {
        "ServerName": "Splice Dev Server", "Version": "10.11.0", "ProductName": "Jellyfin Server",
        "OperatingSystem": "macOS", "OperatingSystemDisplayName": "macOS 15",
        "SystemArchitecture": "Arm64", "Id": "dev-server", "HasPendingRestart": True,
        "HasUpdateAvailable": False, "IsShuttingDown": False,
        "ProgramDataPath": "/srv/jellyfin/data", "CachePath": "/srv/jellyfin/cache",
        "LogPath": "/srv/jellyfin/log", "InternalMetadataPath": "/srv/jellyfin/metadata",
        "TranscodingTempPath": "/srv/jellyfin/transcodes",
        "EncoderLocation": "/usr/bin/ffmpeg", "StartupWizardCompleted": True,
    },
    "counts": {"MovieCount": 18, "SeriesCount": 7, "EpisodeCount": 24, "SongCount": 0,
               "AlbumCount": 0, "ArtistCount": 0, "BookCount": 0, "BoxSetCount": 1,
               "TrailerCount": 0, "MusicVideoCount": 0, "ProgramCount": 0, "ItemCount": 50},
    "sessions": [{
        "Id": "sess-1", "UserId": "u1", "UserName": "leo", "Client": "Splice",
        "DeviceName": "Living Room Mac", "DeviceId": "dev-1", "ApplicationVersion": "0.5.2",
        "RemoteEndPoint": "192.168.1.20", "IsActive": True,
        "LastActivityDate": _iso(0, 5), "SupportsRemoteControl": True,
        "PlayState": {"IsPaused": False, "PositionTicks": 1200000000},
        "NowPlayingItem": {"Id": "m1", "Name": "Arrival", "Type": "Movie"},
    }],
    "tasks": [
        _task("t-scan", "Scan Media Library", "Library", desc="Scan all libraries for new and changed files."),
        _task("t-audio", "Audio Normalization", "Library", desc="Scans files for audio normalization data."),
        _task("t-opt", "Optimize database", "Maintenance", state="Running", progress=42,
              desc="Reorganizes the library database.", triggers=[{"Type": "StartupTrigger"}]),
        _task("t-guide", "Refresh Guide", "Live TV", key="RefreshGuide",
              desc="Downloads new guide data.", triggers=[{"Type": "IntervalTrigger", "IntervalTicks": 432000000000}]),
        _task("t-backup", "Create Backup", "Application", desc="Saves a backup of the server.",
              triggers=[{"Type": "DailyTrigger", "TimeOfDayTicks": 108000000000}]),
    ],
    "activity": {"Items": [
        {"Id": 5, "Name": "leo is playing Arrival on Living Room Mac", "Type": "VideoPlayback",
         "Date": _iso(0, 60), "UserId": "u1", "Severity": "Information",
         "ShortOverview": "IP address: 192.168.1.20"},
        {"Id": 4, "Name": "leo successfully authenticated", "Type": "AuthenticationSucceeded",
         "Date": _iso(0, 900), "UserId": "u1", "Severity": "Information",
         "ShortOverview": "IP address: 192.168.1.20"},
        {"Id": 3, "Name": "Timer conflict on channel 5", "Type": "TimerConflict",
         "Date": _iso(1, 300), "UserId": "", "Severity": "Warning",
         "ShortOverview": "Two recordings overlap"},
        {"Id": 2, "Name": "Library scan failed for path /mnt/media", "Type": "LibraryScanFailed",
         "Date": _iso(2, 100), "UserId": "", "Severity": "Error",
         "ShortOverview": "Access denied"},
    ]},
    "activity_total": 128,
    "drives": [
        {"Name": "Media", "Path": "/srv/jellyfin/media", "Type": "Directory"},
        {"Name": "Recordings", "Path": "/srv/jellyfin/recordings", "Type": "Directory"},
    ],
    "storage": {
        "ProgramDataFolder": {"Path": "/srv/jellyfin/data", "FreeSpace": 420000000000, "UsedSpace": 180000000000},
        "CacheFolder": {"Path": "/srv/jellyfin/cache", "FreeSpace": 420000000000, "UsedSpace": 180000000000},
        "LogFolder": {"Path": "/srv/jellyfin/log", "FreeSpace": 420000000000, "UsedSpace": 180000000000},
        "InternalMetadataFolder": {"Path": "/srv/jellyfin/metadata", "FreeSpace": 420000000000, "UsedSpace": 180000000000},
    },
    "folders": [
        _folder("Movies", "f-movies", "movies", "/Volumes/Plex Media/Movies"),
        _folder("Shows", "f-shows", "tvshows", "/Volumes/Plex Media/Shows"),
    ],
    "users": [_user("u1", "leo", admin=True), _user("u2", "sam", admin=False), _user("u3", "riley", admin=False, hidden=True)],
    "devices": {"Items": [
        {"Name": "Living Room Mac", "CustomName": "", "Id": "dev-1", "LastUserName": "leo",
         "AppName": "Splice", "AppVersion": "0.5.2", "LastUserId": "u1",
         "DateLastActivity": _iso(0, 60)},
        {"Name": "Chrome", "CustomName": "Kitchen tablet", "Id": "dev-2", "LastUserName": "sam",
         "AppName": "Jellyfin Web", "AppVersion": "10.11.0", "LastUserId": "u2",
         "DateLastActivity": _iso(2, 300)},
    ], "TotalRecordCount": 2, "StartIndex": 0},
    "plugins": [
        {"Name": "Intro Skipper", "Version": "1.10.11.24", "ConfigurationFileName": "IntroSkipper.xml",
         "Description": "Skip intros, recaps and credits automatically.", "Id": "plug-intro",
         "CanUninstall": True, "HasImage": True, "Status": "Active"},
        {"Name": "Playback Reporting", "Version": "17.0.0.0", "ConfigurationFileName": "PlaybackReporting.xml",
         "Description": "Collect and show user play statistics.", "Id": "plug-report",
         "CanUninstall": True, "HasImage": False, "Status": "Disabled"},
    ],
    "packages": [
        {"name": "Bookshelf", "description": "Manage your books and metadata.", "overview": "Manage your books",
         "owner": "jellyfin", "category": "Books", "guid": "pkg-books",
         "versions": [{"version": "13.0.0.0", "repositoryUrl": "https://repo.jellyfin.org/manifest.json"},
                      {"version": "12.0.0.0", "repositoryUrl": "https://repo.jellyfin.org/manifest.json"}]},
        {"name": "Intro Skipper", "description": "Skip intros, recaps and credits.", "overview": "Skip intros",
         "owner": "intro-skipper", "category": "General", "guid": "plug-intro",
         "versions": [{"version": "1.11.0.0", "repositoryUrl": "https://intro-skipper.org/manifest.json"},
                      {"version": "1.10.11.24", "repositoryUrl": "https://intro-skipper.org/manifest.json"}]},
        {"name": "Webhooks", "description": "Send notifications to webhooks.", "overview": "Notifications",
         "owner": "jellyfin", "category": "Administration", "guid": "pkg-webhooks",
         "versions": [{"version": "10.0.0.0", "repositoryUrl": "https://repo.jellyfin.org/manifest.json"}]},
    ],
    "repos": [
        {"Name": "Jellyfin Stable", "Url": "https://repo.jellyfin.org/files/plugin/manifest.json", "Enabled": True},
        {"Name": "Intro Skipper", "Url": "https://intro-skipper.org/manifest.json", "Enabled": True},
    ],
    "keys": {"Items": [
        {"Id": 0, "AccessToken": "key-homepage", "DeviceId": "", "AppName": "Homepage",
         "AppVersion": "", "DeviceName": "", "UserId": "00000000000000000000000000000000",
         "IsActive": False, "DateCreated": _iso(30), "DateLastActivity": _iso(20)},
        {"Id": 0, "AccessToken": "key-seerr", "DeviceId": "", "AppName": "Seerr",
         "AppVersion": "", "DeviceName": "", "UserId": "00000000000000000000000000000000",
         "IsActive": False, "DateCreated": _iso(8), "DateLastActivity": _iso(8)},
    ], "TotalRecordCount": 2, "StartIndex": 0},
    "backups": [
        {"ServerVersion": "10.11.0", "BackupEngineVersion": "1.0", "DateCreated": _iso(3),
         "Path": "backup-2026-12-12.zip",
         "Options": {"Database": True, "Metadata": True, "Subtitles": True, "Trickplay": False}},
        {"ServerVersion": "10.11.0", "BackupEngineVersion": "1.0", "DateCreated": _iso(10),
         "Path": "backup-2026-12-05.zip",
         "Options": {"Database": True, "Metadata": True, "Subtitles": False, "Trickplay": False}},
    ],
    "logs": [
        {"Name": "log_20261215.log", "Size": 2132206, "DateCreated": _iso(0, 86400),
         "DateModified": _iso(0, 30)},
        {"Name": "log_20261214.log", "Size": 2526490, "DateCreated": _iso(1, 86400),
         "DateModified": _iso(1, 30)},
        {"Name": "FFmpeg.Transcode-2026-12-14_18-50-38.log", "Size": 13659,
         "DateCreated": _iso(2), "DateModified": _iso(2)},
    ],
    "tuner_types": [{"Name": "HDHomeRun", "Id": "hdhomerun"}, {"Name": "M3U Tuner", "Id": "m3u"},
                    {"Name": "XMLTV", "Id": "xmltv"}],
    "listing_default": {"Type": "xmltv", "Path": "", "Username": "", "Password": "",
                        "ZipCode": "", "Country": "US"},
    "providers": [{"Name": "Default", "Id": "DefaultAuth"}],
    "reset_providers": [{"Name": "Default Password Reset Provider", "Id": "DefaultReset"}],
    "ratings": [
        {"Name": "Unrated", "Value": 0, "RatingScore": {"score": 0, "subScore": 0}},
        {"Name": "G", "Value": 0, "RatingScore": {"score": 100, "subScore": 100}},
        {"Name": "PG", "Value": 0, "RatingScore": {"score": 300, "subScore": 300}},
        {"Name": "PG-13", "Value": 0, "RatingScore": {"score": 500, "subScore": 500}},
        {"Name": "R", "Value": 0, "RatingScore": {"score": 700, "subScore": 700}},
        {"Name": "NC-17", "Value": 0, "RatingScore": {"score": 900, "subScore": 900}},
    ],
    "loc": [{"Name": "English", "Value": "en"}, {"Name": "English (US)", "Value": "en-US"},
            {"Name": "Français", "Value": "fr"}, {"Name": "Deutsch", "Value": "de"},
            {"Name": "Español", "Value": "es"}],
    "countries": [
        {"Name": "United States", "DisplayName": "United States", "TwoLetterISORegionName": "US"},
        {"Name": "United Kingdom", "DisplayName": "United Kingdom", "TwoLetterISORegionName": "GB"},
        {"Name": "France", "DisplayName": "France", "TwoLetterISORegionName": "FR"},
    ],
    "channels": {"Items": []},
    "restarts": [],
    "password_resets": [],
}
ADMIN_LOG = []
ADMIN_DELAY = max(0, int(os.environ.get("SPLICE_ADMIN_DELAY_MS", "0"))) / 1000.0

def generated_png(key, width, height):
    """A deterministic gradient poster with item-specific noise bands (and thus file size)."""
    width = max(8, min(int(width), 1024))
    height = max(8, min(int(height), 1024))
    cache_key = (key, width, height)
    with _IMAGE_LOCK:
        if cache_key in _IMAGE_CACHE:
            return _IMAGE_CACHE[cache_key]
    r, g, b = color_for(key)
    seed = int.from_bytes(hashlib.sha256(key.encode()).digest()[:8], "big")
    rnd = random.Random(seed)
    noise_frac = 0.0 if os.environ.get("SPLICE_DEV_FLAT_IMAGES") else 0.04 + (seed % 15) * 0.012  # 4%..21% noisy rows: varied PNG sizes
    raw = bytearray(width * height * 3)
    pos = 0
    for y in range(height):
        t = y / max(height - 1, 1)
        if rnd.random() < noise_frac:
            row = rnd.randbytes(width * 3)
        else:
            scale = 0.45 + 0.55 * t
            row = bytes((int(r * scale), int(g * scale), int(b * scale))) * width
        raw[pos:pos + width * 3] = row
        pos += width * 3
    png = _png(width, height, raw)
    with _IMAGE_LOCK:
        _IMAGE_CACHE[cache_key] = png
    return png

class BandwidthLimiter:
    """Global token-slot scheduler: all streamed image chunks share one byte rate."""
    def __init__(self, kbps):
        self.rate = max(1, int(kbps * 1024))
        self.lock = threading.Lock()
        self.next_free = time.monotonic()

    def write(self, wfile, data):
        chunk = 4096
        for off in range(0, len(data), chunk):
            piece = data[off:off + chunk]
            now = time.monotonic()
            with self.lock:
                start = max(now, self.next_free)
                duration = len(piece) / self.rate
                self.next_free = start + duration
            if start > now:
                time.sleep(start - now)
            wfile.write(piece)
            wfile.flush()

LIMITER = None

def item(id, kind, name, year=None, **extra):
    tags = {"Primary": f"{id}-tag"} if kind != "Episode" else {}
    backs = [f"{id}-back"] if kind in ("Movie", "Series") else []
    hashes = {}
    if "Primary" in tags:
        hashes["Primary"] = {tags["Primary"]: blurhash_for(tags["Primary"])}
    if backs:
        hashes["Backdrop"] = {backs[0]: blurhash_for(backs[0])}
    d = {
        "Id": id, "Type": kind, "Name": name, "ProductionYear": year,
        "ImageTags": tags,
        "BackdropImageTags": backs,
        "ImageBlurHashes": hashes,
        "UserData": {"Played": False, "IsFavorite": False, "PlaybackPositionTicks": 0},
        "CanDelete": False, "OriginalTitle": name,
    }
    d.update(extra)
    return d

MOVIES = [
    item("m1", "Movie", "Arrival", 2016, Overview="A linguist works with the military to communicate with alien lifeforms.", RunTimeTicks=69600000000, CommunityRating=7.9, OfficialRating="PG-13", Genres=["Drama", "Science Fiction"]),
    item("m2", "Movie", "Blade Runner 2049", 2017, Overview="A young blade runner discovers a secret that could plunge society into chaos.", RunTimeTicks=98400000000, CommunityRating=8.0, Genres=["Science Fiction", "Drama"]),
    item("m3", "Movie", "Dune", 2021, Overview="Paul Atreides travels to the most dangerous planet in the universe.", RunTimeTicks=93000000000, CommunityRating=8.0, Genres=["Science Fiction", "Adventure"]),
    item("m4", "Movie", "Past Lives", 2023, Overview="Two childhood friends reunite in New York decades later.", RunTimeTicks=63000000000, CommunityRating=7.8, Genres=["Romance", "Drama"]),
    item("m5", "Movie", "Aftersun", 2022, Overview="A father and daughter share a holiday in the 1990s.", RunTimeTicks=61200000000, Genres=["Drama"]),
    item("m6", "Movie", "Drive My Car", 2021, Overview="A theater director stages a play in Hiroshima.", RunTimeTicks=107400000000, Genres=["Drama"]),
    item("m7", "Movie", "Paterson", 2016, Overview="A bus driver writes poetry in Paterson, New Jersey.", RunTimeTicks=70800000000, Genres=["Drama", "Comedy"]),
    item("m8", "Movie", "First Cow", 2019, Overview="A cook and a Chinese immigrant start a business in the Oregon Territory.", RunTimeTicks=73200000000, Genres=["Western", "Drama"]),
    item("m9", "Movie", "Perfect Days", 2023, Overview="A Tokyo toilet cleaner takes pleasure in the everyday.", RunTimeTicks=74400000000, Genres=["Drama"]),
    item("m10", "Movie", "Decision to Leave", 2022, Overview="A detective investigates a death and falls for the widow.", RunTimeTicks=82800000000, Genres=["Mystery", "Romance"]),
    item("m11", "Movie", "Everything Everywhere All at Once", 2022, Overview="A laundromat owner is swept into a multiverse adventure.", RunTimeTicks=83400000000, Genres=["Action", "Comedy"]),
    item("m12", "Movie", "The Zone of Interest", 2023, Overview="A commandant's family builds a life beside Auschwitz.", RunTimeTicks=63000000000, Genres=["Drama", "History"]),
    # Subtitle fixture: embedded ASS + PGS and an external SRT; a bitrate cap transcodes it.
    item("m13", "Movie", "Subtitle Test", 2024, Overview="Embedded ASS and PGS tracks plus an external SRT.", RunTimeTicks=3000000000, Bitrate=20000000, Genres=["Drama"]),
    # Search ranking fixtures: weak fuzzy movie hits that must sit below the show "Nathan for You".
    item("m14", "Movie", "Willy Wonka & the Chocolate Factory", 1971, Overview="A poor boy wins a tour of a magical candy factory.", RunTimeTicks=60000000000, Genres=["Family", "Fantasy"]),
    item("m15", "Movie", "Birds of Prey", 2020, Overview="Harley Quinn and a team of unlikely heroes take on a crime lord.", RunTimeTicks=65400000000, Genres=["Action", "Crime"]),
    item("m16", "Movie", "Fantastic Four", 2015, Overview="Four young outsiders gain extraordinary powers.", RunTimeTicks=60000000000, Genres=["Action", "Science Fiction"]),
    item("m17", "Movie", "The Language of the Unknown", 2021, Overview="A translator untangles a disappearing language.", RunTimeTicks=54000000000, Genres=["Drama"]),
    item("m18", "Movie", "King Arthur: Legend of the Sword", 2017, Overview="Arthur rises from the streets to claim his birthright.", RunTimeTicks=75600000000, Genres=["Action", "Adventure"]),
]

SERIES = [
    item("s1", "Series", "Severance", 2022, Status="Continuing", EndDate="2025-03-21T00:00:00.0000000Z",
         Overview="Office workers have their memories surgically divided between work and personal life.",
         Genres=["Drama", "Mystery"], ChildCount=2),
    item("s2", "Series", "The Bear", 2022, Status="Continuing",
         Overview="A chef returns home to run his family's sandwich shop.", Genres=["Drama", "Comedy"], ChildCount=3),
    item("s3", "Series", "Andor", 2022, Status="Ended", EndDate="2025-05-13T00:00:00.0000000Z",
         Overview="A thief becomes a rebel in the early days of the Rebellion.", Genres=["Drama", "Science Fiction"], ChildCount=2),
    item("s4", "Series", "Dark", 2017, Status="Ended", EndDate="2020-06-27T00:00:00.0000000Z",
         Overview="Four families search for a missing child in a German town.", Genres=["Mystery", "Science Fiction"], ChildCount=3),
    item("s5", "Series", "Station Eleven", 2021, Status="Ended", EndDate="2022-01-13T00:00:00.0000000Z",
         Overview="A flu pandemic ends the world as we know it.", Genres=["Drama", "Science Fiction"], ChildCount=1),
    item("s6", "Series", "Twin Peaks", 1990, Status="Ended", EndDate="2017-09-03T00:00:00.0000000Z",
         Overview="An FBI agent investigates a murder in a small town.", Genres=["Mystery", "Drama"], ChildCount=2),
    # Search ranking fixture: an exact/prefix show match that must outrank fuzzy movie matches.
    item("s7", "Series", "Nathan for You", 2013, Status="Ended", EndDate="2017-11-16T00:00:00.0000000Z",
         Overview="Nathan Fielder helps small businesses with absurd strategies.", Genres=["Comedy", "Documentary"], ChildCount=1),
]

SEASONS = {
    "s1": [("se1", "Season 1"), ("se2", "Season 2")],
    "s2": [("se3", "Season 1"), ("se4", "Season 2"), ("se5", "Season 3")],
    "s3": [("se6", "Season 1"), ("se7", "Season 2")],
    "s4": [("se8", "Season 1"), ("se9", "Season 2"), ("se10", "Season 3")],
    "s5": [("se11", "Season 1")],
    "s6": [("se12", "Season 1"), ("se13", "Season 2")],
    "s7": [("se14", "Season 1")],
}

EPISODE_TITLES = {
    "s1": ["Good News About Hell", "Half Loop", "In Perpetuity"],
    "s2": ["System", "Hands", "Brigade"],
    "s3": ["Kassa", "That Would Be Me", "Reckoning"],
    "s4": ["Secrets", "Lies", "Past and Present"],
    "s5": ["Wheel of Fire"],
    "s6": ["Pilot", "Traces to Nowhere"],
    "s7": ["Yogurt Shop", "The Claw"],
}

def episodes(series):
    out = []
    for season_index, (season_id, season_name) in enumerate(SEASONS[series], start=1):
        for number, title in enumerate(EPISODE_TITLES[series], start=1):
            series_name = next((s["Name"] for s in SERIES if s["Id"] == series), series)
            ep = item(f"{series}-{season_index}-{number}", "Episode", title, 2022,
                      SeriesId=series, SeriesName=series_name, SeasonId=season_id, SeasonName=season_name,
                      ParentIndexNumber=season_index, IndexNumber=number,
                      Overview=f"{title} — a sample episode used by the web MVP fixture.",
                      RunTimeTicks=3000000000, CanDelete=True)
            ep["SeriesPrimaryImageTag"] = f"{series}-tag"
            still_tag = f"{ep['Id']}-still"
            ep["ImageTags"] = {"Primary": still_tag}
            ep["ImageBlurHashes"] = {
                "Primary": {
                    f"{series}-tag": blurhash_for(f"{series}-tag"),
                    still_tag: blurhash_for(still_tag),
                }
            }
            out.append(ep)
    return out

ALL_EPISODES = {s["Id"]: episodes(s["Id"]) for s in SERIES}

# Episodes of Severance (s1) carry several audio and subtitle streams, with the stream order
# alternating between episodes so a client can't rely on stream indices: odd-numbered episodes
# list English audio first and the full subtitle before the forced one; even-numbered episodes
# list Spanish audio first and the forced subtitle before the full one. Two matching MKVs are
# generated from the test clip (see make_multi_media) so mpv really sees those tracks.
MULTI_ITEMS = {e["Id"] for e in ALL_EPISODES["s1"]}

def multi_variant(item_id):
    """0 for the Spanish-first ordering, 1 for the English-first ordering."""
    try:
        number = int(item_id.rsplit("-", 1)[-1])
    except ValueError:
        number = 1
    return number % 2

def multi_file(item_id):
    return "clip_multi_a.mkv" if multi_variant(item_id) else "clip_multi_b.mkv"

def multi_streams(item_id):
    """Jellyfin MediaStreams for a multi-track episode, matching the generated MKV order."""
    a = multi_variant(item_id) == 1
    def aud(index, lang, title):
        return {"Index": index, "Type": "Audio", "Codec": "aac", "Channels": 2, "Language": lang, "Title": title}
    def sub(index, lang, title, forced=False, hearing=False):
        return {"Index": index, "Type": "Subtitle", "Codec": "subrip", "Language": lang, "Title": title,
                "IsTextSubtitleStream": True, "IsExternal": False, "IsForced": forced,
                "IsHearingImpaired": hearing}
    video = {"Index": 0, "Type": "Video", "Codec": "h264", "Width": 1280, "Height": 720, "IsDefault": True}
    if a:
        return [video, aud(1, "eng", "English"), aud(2, "spa", "Spanish"),
                sub(3, "eng", "English"), sub(4, "eng", "English (Forced)", forced=True),
                sub(5, "eng", "English SDH", hearing=True)]
    return [video, aud(1, "spa", "Spanish"), aud(2, "eng", "English"),
            sub(3, "eng", "English (Forced)", forced=True), sub(4, "eng", "English"),
            sub(5, "eng", "English SDH", hearing=True)]

def multi_default_audio(item_id):
    return 1 if multi_variant(item_id) == 1 else 2

def multi_full_sub(item_id):
    return 3 if multi_variant(item_id) == 1 else 4

EPISODE_IDS = {e["Id"] for eps in ALL_EPISODES.values() for e in eps}

# ── Media segments (intro / recap / credits) ──────────────────────────────────────────────
# Jellyfin 10.10+ `/MediaSegments/{itemId}` data for the sample items. Every episode except
# Andor's gets an intro (20–45 s) and credits (270–300 s, the clip is five minutes); Severance's
# pilot also opens with a recap, and two movies get credits only ("Skip Credits", no next
# episode). Andor's episodes exercise the older Intro Skipper plugin fallback instead: its
# MediaSegments 404, `/Episode/{id}/IntroTimestamps` answers for the first, and the newer
# `/IntroSkipper/Segments` route for the second. The third (and most movies) have nothing.
def media_segments():
    segs = {}
    for sid, eps in ALL_EPISODES.items():
        if sid == "s3":
            continue
        for e in eps:
            out = []
            if sid == "s1" and e.get("IndexNumber") == 1:
                out.append(("Recap", 2.0, 14.0))
            out.append(("Intro", 20.0, 45.0))
            out.append(("Outro", 270.0, 300.0))
            segs[e["Id"]] = out
    segs["m1"] = [("Outro", 280.0, 300.0)]
    segs["m2"] = [("Outro", 285.0, 300.0)]
    return segs

SEGMENTS = media_segments()
# The legacy plugin's /Episode/{id}/IntroTimestamps answer (seconds, as the old plugin sent).
LEGACY_INTRO = {"s3-1-1": {"Valid": True, "IntroStart": 20.0, "IntroEnd": 45.0, "CreditsStart": 270.0}}
# The newer plugin's /IntroSkipper/Segments answer (mixed seconds here).
PLUGIN_SEGMENTS = {"s3-1-2": {"Items": [
    {"Type": "Intro", "Start": 20.0, "End": 45.0},
    {"Type": "Outro", "Start": 270.0, "End": 300.0},
]}}

def series_item(series_id):
    return next((s for s in SERIES if s["Id"] == series_id), None)

# ── Playback state: the resume points that reports move ────────────────────────────────────

CLIP_SECONDS = 300
CLIP_TICKS = CLIP_SECONDS * 10_000_000
# Trickplay: two resolutions so the client picks by display scale (~240 px x scale), sheets of
# 5x3 thumbnails every 10 s (15 per sheet, 30 thumbnails = 2 full sheets).
TRICKPLAY_WIDTHS = [(320, 180), (480, 270)]
TRICKPLAY_INTERVAL = 10
TRICKPLAY_TILE = (5, 3)
# Chapter markers every minute, with a thumbnail taken from the clip at its start.
CHAPTERS = [("Opening", 0), ("The Search", 60), ("The Arrival", 120), ("The Truth", 180), ("Finale", 240)]
# A file the server can't read: its stream 404s, so a client's error path can be tried.
BROKEN_ITEMS = {"m12"}
# Fake containers: these need a remux for AVPlayer (HLS); everything else is an MP4.
MKV_ITEMS = {"m2", "m13"} | {e["Id"] for e in ALL_EPISODES["s3"]}
LOCK = threading.Lock()
# Remote-search subtitle downloads: item id -> list of {"show_at": wall time, "stream": MediaStream}.
# Jellyfin saves the subtitle synchronously, then adds the stream on its next metadata refresh;
# the server also numbers all streams afresh, shifting embedded tracks to higher indices.
DOWNLOADED_SUBS = {}
SUBTITLE_DOWNLOAD_DELAY = 1.5
# Favourites/watchlist for travel mode's third priority (Movies and Series ids).
FAVORITES = {"m3", "m9", "s2"}
# Multiplier for the MediaSource Size PlaybackInfo reports (--scale-sizes), so travel-mode
# plans can be exercised against realistic gigabyte budgets with the tiny test clip.
SIZE_SCALE = 1.0
# item id -> (position ticks, played). Seeded with the two in-progress episodes the fixture
# always had, plus a movie, so Continue Watching has something to resume.
USERDATA = {
    ALL_EPISODES["s1"][0]["Id"]: (1_200_000_000, False),
    ALL_EPISODES["s2"][1]["Id"]: (2_400_000_000, False),
    "m1": (600_000_000, False),
}
# Most recently played first, as Continue Watching orders it.
ORDER = [ALL_EPISODES["s1"][0]["Id"], ALL_EPISODES["s2"][1]["Id"], "m1"]

# ── A varied, deterministic library for the filter bar ──────────────────────────────────────
# The 12 handcrafted movies and 6 shows above stay as they are for Home / detail scenes; the
# rest of the movies (1487 total) and shows (148 total) are generated deterministically with
# varied genres, decades, scores, content ratings, runtimes, studios and 4K/HD/HDR streams, so
# genre/year/rating/length/quality/studio filters all have something to chew on.

GENRE_POOL = [
    "Drama", "Comedy", "Horror", "Action", "Science Fiction", "Thriller", "Romance",
    "Animation", "Documentary", "Mystery", "Adventure", "Fantasy", "Crime", "Family",
    "Western", "History", "Music", "War",
]
STUDIO_POOL = [
    "A24", "Neon", "Universal Pictures", "Warner Bros.", "Paramount Pictures", "Sony Pictures",
    "Walt Disney Pictures", "20th Century Studios", "MUBI", "Criterion", "Lionsgate", "Focus Features",
]
NETWORK_POOL = ["HBO", "Netflix", "AMC", "FX", "BBC", "Apple TV+", "Showtime", "Hulu", "Prime Video", "Disney+"]
ADJECTIVES = [
    "Silent", "Last", "Hidden", "Burning", "Quiet", "Distant", "Golden", "Broken", "Midnight",
    "Wandering", "Frozen", "Gentle", "Electric", "Hollow", "Scarlet", "Wandering", "Secret",
    "Endless", "Fading", "Northern", "Paper", "Crimson", "Sleeping", "Restless", "Silver",
    "Wild", "Forgotten", "Lonely", "Bright", "Velvet", "Iron", "Summer", "Winter", "Velvet",
    "Crooked", "Perfect", "Strange", "Dusty", "Neon", "Pale",
]
NOUNS = [
    "Harbor", "Garden", "City", "River", "Hotel", "Country", "Frontier", "Island", "Road",
    "Mirror", "Promise", "Signal", "Season", "House", "Station", "Journey", "Wedding", "Letter",
    "Mountain", "Forest", "Ocean", "Orchard", "Village", "Theater", "Kingdom", "Border",
    "Summer", "Winter", "Echo", "Shadow", "Horizon", "Archive", "Garden", "Express", "Empire",
    "Melody", "Theory", "Coast", "Valley", "Machine",
]
DECADE_WEIGHTS = (
    [2020] * 30 + [2010] * 25 + [2000] * 18 + [1990] * 12
    + [1980] * 8 + [1970] * 4 + [1960] * 2 + [1950] * 1
)
CONTENT_RATINGS = ["PG-13", "R", "PG", "G", "R", "PG-13", "R", "PG-13", "PG", "G", None]
TV_RATINGS = ["TV-MA", "TV-14", "TV-PG", "TV-MA", "TV-14", "TV-G"]

FAVORITES.update(["m3", "m9", "s2"])


def video_streams(height, hdr):
    return [
        {"Index": 0, "Type": "Video", "Codec": "hevc" if (height >= 2160 or hdr) else "h264",
         "Width": int(round(height * 16 / 9)), "Height": height,
         "VideoRange": "HDR" if hdr else "SDR", "VideoRangeType": "HDR10" if hdr else "SDR",
         "IsDefault": True},
        {"Index": 1, "Type": "Audio", "Codec": "aac", "Channels": 2, "Language": "eng", "IsDefault": True},
    ]


def studio(name):
    return {"Name": name, "Id": "studio-" + re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")}


def item_height(x):
    height, hdr = 0, False
    for st in x.get("MediaStreams") or []:
        if st.get("Type") == "Video":
            height = max(height, int(st.get("Height") or 0))
            vt = str(st.get("VideoRangeType") or "").lower()
            vr = str(st.get("VideoRange") or "").lower()
            if vr == "hdr" or "hdr" in vt or "dovi" in vt or vt == "hlg":
                hdr = True
    return height, hdr


# Fill in the handcrafted movies' optional filter fields without changing their identity.
ORIGINAL_MOVIE_EXTRAS = {
    "m1": ("Paramount Pictures", 1080, False, "PG-13", 7.9, "R"),
    "m2": ("Warner Bros.", 2160, True, "R", 8.0, "R"),
    "m3": ("Warner Bros.", 2160, True, "PG-13", 8.0, "PG-13"),
    "m4": ("A24", 1080, False, "PG-13", 7.8, "PG-13"),
    "m5": ("A24", 1080, False, "R", 7.4, "R"),
    "m6": ("Criterion", 1080, False, "R", 7.6, "R"),
    "m7": ("Focus Features", 1080, False, "R", 7.4, "R"),
    "m8": ("A24", 1080, False, "PG-13", 7.1, "PG-13"),
    "m9": ("MUBI", 1080, False, "PG", 7.9, "PG"),
    "m10": ("MUBI", 1080, False, "R", 7.3, "R"),
    "m11": ("A24", 1080, False, "R", 7.8, "R"),
    "m12": ("A24", 1080, False, "PG-13", 7.4, "PG-13"),
    "m13": ("A24", 1080, False, "PG-13", 7.0, "PG-13"),
    "m14": ("Paramount Pictures", 1080, False, "G", 7.8, "G"),
    "m15": ("Warner Bros.", 1080, False, "R", 6.1, "R"),
    "m16": ("20th Century Fox", 1080, False, "PG-13", 4.3, "PG-13"),
    "m17": ("MUBI", 1080, False, "PG", 7.0, "PG"),
    "m18": ("Warner Bros.", 1080, False, "PG-13", 6.2, "PG-13"),
}
for _i, _m in enumerate(MOVIES):
    studio_name, height, hdr, content_rating, score, _ = ORIGINAL_MOVIE_EXTRAS[_m["Id"]]
    _m.setdefault("OfficialRating", content_rating)
    _m.setdefault("CommunityRating", score)
    _m["Studios"] = [studio(studio_name)]
    if _m["Id"] in ("m1", "m2"):
        _m["Studios"].append(studio("Netflix"))
    _m["MediaStreams"] = video_streams(height, hdr)
    _m["DateCreated"] = f"2024-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z"
    _m["PremiereDate"] = f"{_m.get('ProductionYear') or 2000:04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z"

# 1475 generated movies → 1487 total, so the "X of 1487 titles" header has the real scale.
_gen_movies = []
for _i in range(1475):
    _a = _i % len(ADJECTIVES)
    _n = (_i // len(ADJECTIVES)) % len(NOUNS)
    _title = f"The {ADJECTIVES[_a]} {NOUNS[_n]}"
    _decade = DECADE_WEIGHTS[_i % len(DECADE_WEIGHTS)]
    _year = _decade + ((_i * 7 + _i // 3) % 10) if _decade != 2020 else 2020 + (_i % 6)
    _genres = [GENRE_POOL[_i % len(GENRE_POOL)], GENRE_POOL[(_i * 5 + 3) % len(GENRE_POOL)]]
    if _i % 3 == 0:
        _third = GENRE_POOL[(_i * 11 + 7) % len(GENRE_POOL)]
        if _third not in _genres:
            _genres.append(_third)
    _rating = CONTENT_RATINGS[_i % len(CONTENT_RATINGS)]
    _score = round(5.0 + ((_i * 29) % 50) / 10.0, 1)
    _len_bucket = _i % 10
    if _len_bucket < 3:
        _minutes = 76 + (_i % 14)          # 76–89 min
    elif _len_bucket < 7:
        _minutes = 92 + (_i % 27)          # 92–118 min
    else:
        _minutes = 124 + (_i % 55)         # 124–178 min
    _ticks = _minutes * 60 * 10_000_000
    if _i % 13 == 0:
        _height, _hdr = 480, False
    elif _i % 5 == 0:
        _height, _hdr = 2160, True
    elif _i % 7 == 0:
        _height, _hdr = 1080, True
    else:
        _height, _hdr = 1080, False
    _studios = [studio(STUDIO_POOL[_i % len(STUDIO_POOL)])]
    if _i % 4 == 0:
        _second = STUDIO_POOL[(_i * 3 + 5) % len(STUDIO_POOL)]
        if _second != _studios[0]["Name"]:
            _studios.append(studio(_second))
    _extra = dict(
        RunTimeTicks=_ticks, CommunityRating=_score,
        Genres=_genres, Studios=_studios, MediaStreams=video_streams(_height, _hdr),
        DateCreated=f"{2020 + (_i % 6):04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        PremiereDate=f"{_year:04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        Overview=f"{_title} — a sample title generated for the filter bar fixture.",
    )
    if _rating is not None:
        _extra["OfficialRating"] = _rating
    _gen_movies.append(item(f"m{len(MOVIES) + _i + 1}", "Movie", _title, _year, **_extra))
    if _i % 9 == 0:
        USERDATA[_gen_movies[-1]["Id"]] = (0, True)
    elif _i % 17 == 0:
        USERDATA[_gen_movies[-1]["Id"]] = (max(1, _ticks // 3), False)
    if _i % 11 == 0:
        FAVORITES.add(_gen_movies[-1]["Id"])
MOVIES.extend(_gen_movies)
USERDATA["m3"] = (0, True)
USERDATA["m5"] = (0, True)
USERDATA["m8"] = (0, True)
for _fav in ("m1", "m4", "m9"):
    FAVORITES.add(_fav)

# Fill in the handcrafted shows' ratings, networks and scores.
ORIGINAL_SERIES_EXTRAS = {
    "s1": ("Apple TV+", "TV-MA", 8.7), "s2": ("FX", "TV-MA", 8.5), "s3": ("Disney+", "TV-14", 8.2),
    "s4": ("Netflix", "TV-MA", 8.7), "s5": ("HBO", "TV-MA", 7.8), "s6": ("Showtime", "TV-MA", 8.8),
    "s7": ("Comedy Central", "TV-14", 8.7),
}
for _s in SERIES:
    _network, _rating, _score = ORIGINAL_SERIES_EXTRAS[_s["Id"]]
    _s.setdefault("OfficialRating", _rating)
    _s.setdefault("CommunityRating", _score)
    _s["Studios"] = [studio(_network)]
    _s["DateCreated"] = "2023-06-15T00:00:00Z"
    _s["PremiereDate"] = f"{_s.get('ProductionYear') or 2000:04d}-01-10T00:00:00Z"
next(x for x in SERIES if x["Id"] == "s5")["Studios"].append(studio("A24"))
FAVORITES.add("s1")
USERDATA["s3"] = (0, True)

# 142 generated shows → 148 total.
_gen_series = []
for _i in range(142):
    _a = _i % len(ADJECTIVES)
    _n = (_i // len(ADJECTIVES)) % len(NOUNS)
    _title = f"{ADJECTIVES[_a]} {NOUNS[_n]}"
    _decade = DECADE_WEIGHTS[_i % len(DECADE_WEIGHTS)]
    _year = _decade + ((_i * 3 + _i // 2) % 10) if _decade != 2020 else 2020 + (_i % 6)
    _status = "Continuing" if _i % 4 != 0 else "Ended"
    _genres = [GENRE_POOL[_i % len(GENRE_POOL)], GENRE_POOL[(_i * 5 + 2) % len(GENRE_POOL)]]
    _extra = dict(
        Status=_status, EndDate=f"{_year + 1}-05-01T00:00:00.0000000Z",
        CommunityRating=round(6.0 + ((_i * 23) % 36) / 10.0, 1),
        OfficialRating=TV_RATINGS[_i % len(TV_RATINGS)], Genres=_genres,
        Studios=[studio(NETWORK_POOL[_i % len(NETWORK_POOL)])], ChildCount=1 + _i % 4,
        DateCreated=f"{2020 + (_i % 6):04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        PremiereDate=f"{_year:04d}-{(1 + _i % 12):02d}-{(1 + _i % 27):02d}T00:00:00Z",
        Overview=f"{_title} — a sample show generated for the filter bar fixture.",
    )
    _gen_series.append(item(f"s{len(SERIES) + _i + 1}", "Series", _title, _year, **_extra))
    if _i % 7 == 0:
        FAVORITES.add(_gen_series[-1]["Id"])
    if _i % 5 == 0:
        USERDATA[_gen_series[-1]["Id"]] = (0, True)
SERIES.extend(_gen_series)

# ── Collections (BoxSets), Playlists and sample audio tracks ───────────────────────────────
# Audio tracks live outside the Movies/Shows libraries; they exist so mixed audio/video
# playlists can be exercised. Collections and playlists are mutable fixture state.
AUDIO = [
    item("a1", "Audio", "Midnight City", 2011, Artists=["M83"], Album="Hurry Up, We're Dreaming", RunTimeTicks=2430000000),
    item("a2", "Audio", "Nightcall", 2011, Artists=["Kavinsky"], Album="OutRun", RunTimeTicks=2580000000),
    item("a3", "Audio", "Space Song", 2015, Artists=["Beach House"], Album="Depression Cherry", RunTimeTicks=3200000000),
    item("a4", "Audio", "Dreams", 1977, Artists=["Fleetwood Mac"], Album="Rumours", RunTimeTicks=2570000000),
    item("a5", "Audio", "The Night We Met", 2015, Artists=["Lord Huron"], Album="Strange Trails", RunTimeTicks=2080000000),
    item("a6", "Audio", "Mystery of Love", 2017, Artists=["Sufjan Stevens"], Album="Call Me by Your Name", RunTimeTicks=2480000000),
]
AUDIO_BY_ID = {x["Id"]: x for x in AUDIO}

def boxset(id, name, overview, item_ids):
    d = item(id, "BoxSet", name, None, Overview=overview, ChildCount=len(item_ids))
    d["BackdropImageTags"] = [f"{id}-back"]
    d["ImageBlurHashes"]["Backdrop"] = {f"{id}-back": blurhash_for(f"{id}-back")}
    return {"item": d, "item_ids": list(item_ids)}

def playlist_fixture(id, name, media_type, overview, item_ids):
    d = item(id, "Playlist", name, None, Overview=overview, ChildCount=len(item_ids), MediaType=media_type)
    d["BackdropImageTags"] = [f"{id}-back"]
    d["ImageBlurHashes"]["Backdrop"] = {f"{id}-back": blurhash_for(f"{id}-back")}
    entries = [{"EntryId": f"pe-{id}-{i}", "ItemId": mid} for i, mid in enumerate(item_ids)]
    return {"item": d, "entries": entries}

COLLECTIONS = [
    boxset("col1", "Sci-Fi Essentials", "Big ideas, far-off worlds and a few quiet futures — a starter shelf for when you want to think after the credits roll.", ["m1", "m2", "s3"]),
    boxset("col2", "A24 Gems", "Quiet, particular films from the A24 shelf, from Past Lives to Perfect Days.", ["m4", "m5", "m8", "m9", "m11"]),
    boxset("col3", "Comfort Rewatches", "Easy favourites for a Sunday afternoon on the couch.", ["m4", "m7", "m9", "s2"]),
    boxset("col4", "Weekend Marathon", "Shows worth clearing a weekend for.", ["s1", "s2", "s3"]),
    boxset("col5", "Dune Collection", "Dune and its neighbouring desert epics, gathered in one place.", ["m3", "m2"]),
]
PLAYLISTS = [
    playlist_fixture("pl1", "Friday Night Queue", "Video", "A few big-screen favourites queued up for the end of the week.", ["m2", "s1-1-1", "m11", "m3"]),
    playlist_fixture("pl2", "Mixed Bag", "Video", "A little of everything: two films and three songs for when you can't decide.", ["m9", "a1", "a4", "s2-1-1", "a3"]),
    playlist_fixture("pl3", "Rainy Day Mix", "Audio", "Slow, hazy songs for grey afternoons.", ["a3", "a5", "a6", "a2"]),
    playlist_fixture("pl4", "Dune Weekend", "Video", "A long weekend in the desert: Dune, Blade Runner 2049 and Arrival.", ["m3", "m2", "m1"]),
]
NEXT_COLLECTION = [10]
NEXT_PLAYLIST = [10]
NEXT_ENTRY = [1000]

def media_by_id(item_id):
    for pool in (MOVIES, SERIES, AUDIO):
        for x in pool:
            if x["Id"] == item_id:
                return x
    for eps in ALL_EPISODES.values():
        for e in eps:
            if e["Id"] == item_id:
                return e
    for c in COLLECTIONS:
        if c["item"]["Id"] == item_id:
            return c["item"]
    for pl in PLAYLISTS:
        if pl["item"]["Id"] == item_id:
            return pl["item"]
    return None

def collection_by_id(cid):
    return next((c for c in COLLECTIONS if c["item"]["Id"] == cid), None)

def playlist_by_id(pid):
    return next((p for p in PLAYLISTS if p["item"]["Id"] == pid), None)

def collection_out(c):
    d = dict(c["item"])
    d["ChildCount"] = len(c["item_ids"])
    return d

def playlist_out(p):
    d = dict(p["item"])
    d["ChildCount"] = len(p["entries"])
    return d

# ── People and their filmography (person pages, clickable cast rows) ────────────────────────
PEOPLE = {
    "p1": {"Name": "Amy Adams", "Overview": "Amy Lou Adams is an American actress known for both comedic and dramatic roles, including Arrival, American Hustle and Sharp Objects.", "PremiereDate": "1974-08-20T00:00:00.0000000Z", "ProductionLocations": ["Vicenza, Italy"], "ProviderIds": {"IMDb": "nm0000261", "Tmdb": "9273"}},
    "p2": {"Name": "Denis Villeneuve", "Overview": "Denis Villeneuve is a Canadian filmmaker behind Arrival, Blade Runner 2049 and Dune.", "PremiereDate": "1967-10-03T00:00:00.0000000Z", "ProductionLocations": ["Trois-Rivières, Quebec, Canada"], "ProviderIds": {"IMDb": "nm0898288", "Tmdb": "137427"}},
    "p3": {"Name": "Sofia Vergara", "Overview": "Sofia Margarita Vergara Vergara (born July 10, 1972) is a Colombian and American actress and model. She was the highest-paid actress in American television from 2013 to 2020.\n\nVergara rose to prominence while co-hosting two television shows for Spanish-language television network Univision in the late 1990s. Her first notable acting job in English was in the film Chasing Papi (2003). She subsequently appeared in Four Brothers (2005) and Tyler Perry's comedies Meet the Browns (2008) and Madea Goes to Jail (2009), receiving an ALMA Award nomination for the latter. In 2009, she began playing Gloria Delgado-Pritchett in the ABC comedy series Modern Family, for which she was nominated for four Golden Globe Awards, four Primetime Emmy Awards and eleven Screen Actors Guild Awards.", "PremiereDate": "1972-07-10T00:00:00.0000000Z", "ProductionLocations": ["Barranquilla, Colombia"], "ProviderIds": {"IMDb": "nm0005525", "Tmdb": "1923"}},
    "p4": {"Name": "Chadwick Boseman", "Overview": "Chadwick Boseman was an American actor known for portraying Jackie Robinson in 42, James Brown in Get on Up, and T'Challa / Black Panther in the Marvel Cinematic Universe. He died in 2020 after a private battle with colon cancer.", "PremiereDate": "1976-11-29T00:00:00.0000000Z", "EndDate": "2020-08-28T00:00:00.0000000Z", "ProductionLocations": ["Anderson, South Carolina, USA"], "ProviderIds": {"IMDb": "nm1569276", "Tmdb": "1190668"}},
    "p5": {"Name": "Jeremy Renner", "Overview": "Jeremy Lee Renner is an American actor.", "PremiereDate": "1971-01-07T00:00:00.0000000Z", "ProductionLocations": ["Modesto, California, USA"], "ProviderIds": {"IMDb": "nm0719637", "Tmdb": "17604"}},
    "p6": {"Name": "Forest Whitaker", "Overview": "Forest Steven Whitaker is an American actor, producer and director.", "PremiereDate": "1961-07-15T00:00:00.0000000Z", "ProductionLocations": ["Longview, Texas, USA"], "ProviderIds": {"IMDb": "nm0001845", "Tmdb": "2178"}},
    "p7": {"Name": "Adam Scott", "Overview": "Adam Paul Scott is an American actor and comedian.", "PremiereDate": "1973-04-03T00:00:00.0000000Z", "ProductionLocations": ["Santa Cruz, California, USA"], "ProviderIds": {"IMDb": "nm0779465"}},
    "p8": {"Name": "Britt Lower", "Overview": "Brittany Anne Lower is an American actress.", "PremiereDate": "1985-08-02T00:00:00.0000000Z", "ProductionLocations": ["Heyworth, Illinois, USA"], "ProviderIds": {"IMDb": "nm3254031"}},
}

def person_cast(pid, role=None, kind="Actor"):
    p = PEOPLE[pid]
    out = {"Id": pid, "Name": p["Name"], "Type": kind, "PrimaryImageTag": f"{pid}-tag"}
    if role: out["Role"] = role
    return out

def attach_people(ids, people):
    for item_id in ids:
        x = next((i for i in MOVIES + SERIES if i["Id"] == item_id), None)
        if x is None:
            x = next((e for eps in ALL_EPISODES.values() for e in eps if e["Id"] == item_id), None)
        if x is not None:
            x.setdefault("People", []).extend(person_cast(*p) for p in people)

attach_people(["m1"], [("p1", "Louise Banks"), ("p5", "Ian Donnelly"), ("p6", "Colonel Weber"), ("p2", "Director", "Director")])
attach_people(["m2", "m3"], [("p2", "Director", "Director")])
attach_people(["m4", "m5", "m7", "m8", "m9", "m10", "m11", "m15", "m16", "m17"], [("p3", "Actor")])
attach_people(["m15", "m16", "m18"], [("p4", "Actor")])
attach_people(["s1"], [("p7", "Mark Scout"), ("p8", "Helly R."), ("p3", "Actor")])
attach_people(["s2", "s3", "s5"], [("p3", "Actor")])
attach_people(["s6"], [("p4", "Actor")])
attach_people(["s2-%d-%d" % (season, ep) for season in (1, 2, 3) for ep in (1, 2, 3)], [("p3", "Actor")])
attach_people(["s3-1-1", "s3-1-2", "s3-1-3"], [("p4", "Actor")])
FAVORITES.add("p3")

def person_dto(pid):
    p = PEOPLE[pid]
    tag = f"{pid}-tag"
    d = {
        "Id": pid, "Type": "Person", "Name": p["Name"], "Overview": p.get("Overview", ""),
        "PremiereDate": p.get("PremiereDate"), "EndDate": p.get("EndDate"),
        "ProductionLocations": p.get("ProductionLocations", []),
        "ProviderIds": p.get("ProviderIds", {}),
        "ImageTags": {"Primary": tag},
        "ImageBlurHashes": {"Primary": {tag: blurhash_for(tag)}},
        "BackdropImageTags": [], "UserData": {"IsFavorite": pid in FAVORITES},
    }
    return d

STUDIO_LOGO_NAMES = {"A24", "Warner Bros.", "HBO", "Netflix", "Paramount Pictures"}

# Query helpers that mirror Jellyfin's `/Items` filters and sorts for the fixture.
def qarg(query, name, default=None):
    for k, v in query.items():
        if k.lower() == name.lower():
            return v[0] if v else default
    return default


def qbool(query, name):
    raw = qarg(query, name)
    if raw is None or raw == "":
        return None
    return str(raw).lower() == "true"


def split_pipe(raw):
    if not raw:
        return []
    if "|" in raw:
        return [p.strip() for p in raw.split("|") if p.strip()]
    return [p.strip() for p in raw.split(",") if p.strip()]


def split_comma(raw):
    if not raw:
        return []
    return [p.strip() for p in raw.split(",") if p.strip()]


def query_items(pool, query):
    genres = [g.lower() for g in split_pipe(qarg(query, "genres"))]
    years = set(int(y) for y in split_comma(qarg(query, "years")) if y.lstrip("-").isdigit())
    ratings = [r.lower() for r in split_pipe(qarg(query, "officialratings"))]
    min_cr_raw = qarg(query, "mincommunityrating")
    min_cr = float(min_cr_raw) if min_cr_raw not in (None, "") else None
    filters = [f.lower() for f in split_comma(qarg(query, "filters"))]
    is_played = qbool(query, "isplayed")
    is_favorite = qbool(query, "isfavorite")
    is_4k = qbool(query, "is4k")
    is_hd = qbool(query, "ishd")
    studios = [s.lower() for s in split_pipe(qarg(query, "studios"))]
    statuses = [s.lower() for s in split_comma(qarg(query, "seriesstatus"))]
    person_ids = set(split_comma(qarg(query, "personids")))

    matched = []
    for x in pool:
        with LOCK:
            pos, played = USERDATA.get(x["Id"], (0, False))
        fav = x["Id"] in FAVORITES
        xgenres = [g.lower() for g in x.get("Genres", [])]
        if genres and not any(g in xgenres for g in genres):
            continue
        if person_ids and not any(p.get("Id") in person_ids for p in x.get("People", [])):
            continue
        if years and x.get("ProductionYear") not in years:
            continue
        if ratings and (x.get("OfficialRating") or "").lower() not in ratings:
            continue
        if min_cr is not None and (x.get("CommunityRating") or 0) < min_cr:
            continue
        if is_played is not None and played != is_played:
            continue
        if is_favorite is not None and fav != is_favorite:
            continue
        ok = True
        for tok in filters:
            if tok in ("isunplayed", "unplayed") and played:
                ok = False
            elif tok == "isplayed" and not played:
                ok = False
            elif tok == "isresumable" and not (pos > 0 and not played):
                ok = False
            elif tok == "isfavorite" and not fav:
                ok = False
        if not ok:
            continue
        height, _hdr = item_height(x)
        if is_4k is not None and (height >= 2160) != is_4k:
            continue
        if is_hd is not None and (height >= 720) != is_hd:
            continue
        if studios:
            xstudios = [(st.get("Name") or "").lower() for st in x.get("Studios", [])]
            if not any(s in xstudios for s in studios):
                continue
        if statuses and (x.get("Status") or "").lower() not in statuses:
            continue
        matched.append(x)

    sort_by = (qarg(query, "sortby") or "SortName").split(",")[0].strip().lower()
    order = (qarg(query, "sortorder") or "Ascending").split(",")[0].strip().lower()
    def sort_key(x):
        if sort_by in ("sortname", "name"):
            v = x["Name"].lower()
        elif sort_by == "datecreated":
            v = x.get("DateCreated") or ""
        elif sort_by in ("premieredate", "startdate"):
            v = x.get("PremiereDate") or ""
        elif sort_by == "communityrating":
            v = float(x.get("CommunityRating") or 0)
        elif sort_by == "runtime":
            v = int(x.get("RunTimeTicks") or 0)
        elif sort_by == "productionyear":
            v = int(x.get("ProductionYear") or 0)
        else:
            v = x["Name"].lower()
        return (v, x["Id"])
    if sort_by == "random":
        import random
        matched.sort(key=lambda x: x["Id"])
        random.Random(len(matched)).shuffle(matched)
    else:
        matched.sort(key=sort_key, reverse=(order == "descending"))

    total = len(matched)
    start_raw = qarg(query, "startindex")
    start = int(start_raw) if start_raw not in (None, "") else 0
    limit_raw = qarg(query, "limit")
    limit = int(limit_raw) if limit_raw not in (None, "") else 0
    page_items = matched[start:start + limit] if limit > 0 else matched[start:]
    return page_items, total


def find(item_id):
    for x in MOVIES + SERIES + AUDIO:
        if x["Id"] == item_id:
            return x
    for eps in ALL_EPISODES.values():
        for e in eps:
            if e["Id"] == item_id:
                return e
    return None

def ud(x):
    """A copy of `x` with its UserData as the reports left it."""
    x = dict(x)
    with LOCK:
        pos, played = USERDATA.get(x["Id"], (0, False))
    total = x.get("RunTimeTicks") or CLIP_TICKS
    x["UserData"] = {"Played": played, "IsFavorite": x["Id"] in FAVORITES, "PlaybackPositionTicks": pos}
    if pos and total:
        x["UserData"]["PlayedPercentage"] = round(100.0 * pos / total, 1)
    return x

def uds(xs):
    return [ud(x) for x in xs]

def home(enable_resumable=True):
    """The three Home rows, shaped like a real server's.

    NextUp follows Jellyfin's `enableResumable` (default true): a show whose episode is in
    progress has that episode as its next-up episode, so it lands in both rows unless the
    client asks for `enableResumable=false` as jellyfin-web does.
    """
    with LOCK:
        ids = [i for i in ORDER if USERDATA.get(i, (0, False))[0] > 0 and not USERDATA[i][1]]
    resume = [ud(find(i)) for i in ids if find(i)]
    next_up = [ud(ALL_EPISODES["s3"][0])]
    if enable_resumable:
        first = ALL_EPISODES["s1"][0]["Id"]
        next_up.insert(0, ud(find(first)))
    latest = [{"Items": uds(MOVIES[:6] + SERIES[:2])}]
    return resume, next_up, latest

def reported(path, body):
    """Playing / Progress / Stopped: log it and move the item's resume point."""
    item_id = body.get("ItemId")
    ticks = int(body.get("PositionTicks") or 0)
    print(f"report {path.rsplit('/', 1)[-1] if path != '/Sessions/Playing' else 'Playing'} item={item_id} "
          f"pos={ticks / 1e7:.1f}s event={body.get('EventName', '')} paused={body.get('IsPaused')} "
          f"method={body.get('PlayMethod', '')} session={body.get('PlaySessionId')}", flush=True)
    x = find(item_id) if item_id else None
    if not x:
        return
    # Every item plays the same clip, so "watched" is judged against the clip's length.
    total = CLIP_TICKS
    with LOCK:
        if path.endswith("Stopped"):
            # Jellyfin's defaults: past 90% is watched, under 5% isn't a resume point.
            if ticks >= 0.9 * total:
                USERDATA[item_id] = (0, True)
            elif ticks < 0.05 * total:
                USERDATA[item_id] = (0, USERDATA.get(item_id, (0, False))[1])
            else:
                USERDATA[item_id] = (ticks, False)
        else:
            USERDATA[item_id] = (ticks, False)
        if item_id in ORDER:
            ORDER.remove(item_id)
        ORDER.insert(0, item_id)

# ── Test media ─────────────────────────────────────────────────────────────────────────────

MEDIA = None  # --media, set at startup

def make_media(media):
    """The test clip, its HLS copy and WebVTT rendition, and the subtitle fixture (m13.mkv
    with embedded ASS + PGS plus standalone .ass/.sup/.srt files), made once with ffmpeg."""
    hls = os.path.join(media, "hls")
    os.makedirs(hls, exist_ok=True)
    clip = os.path.join(media, "clip.mp4")
    if not os.path.exists(clip):
        if not shutil.which("ffmpeg"):
            print("dev-jellyfin: ffmpeg not found; playback routes will 404", file=sys.stderr)
            return
        print("dev-jellyfin: generating the test clip…", flush=True)
        part = os.path.join(media, "clip.part.mp4")
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", f"testsrc=size=1280x720:rate=30:duration={CLIP_SECONDS}",
            "-f", "lavfi", "-i", f"sine=frequency=440:beep_factor=4:sample_rate=48000:duration={CLIP_SECONDS}",
            "-c:v", "libx264", "-profile:v", "main", "-pix_fmt", "yuv420p", "-preset", "veryfast",
            "-crf", "28", "-g", "60", "-keyint_min", "60", "-sc_threshold", "0",
            "-c:a", "aac", "-b:a", "96k", "-ac", "2", "-movflags", "+faststart", part], check=True)
        os.replace(part, clip)
    if not shutil.which("ffmpeg"):
        print("dev-jellyfin: ffmpeg not found; playback routes will 404", file=sys.stderr)
        return
    if not os.path.exists(os.path.join(hls, "main.m3u8")):
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y", "-i", clip, "-c", "copy", "-f", "hls",
            "-hls_time", "6", "-hls_playlist_type", "vod",
            "-hls_segment_filename", os.path.join(hls, "seg%03d.ts"), os.path.join(hls, "main.m3u8")], check=True)
    def cue_lines(text):
        out = []
        for t in range(0, CLIP_SECONDS, 10):
            a, b = t + 1, t + 6
            out.append(f"{a // 60:02d}:{a % 60:02d}.000 --> {b // 60:02d}:{b % 60:02d}.000\n"
                       f"{text} at {t // 60}:{t % 60:02d}\n")
        return out
    def srt_text(text):
        out = []
        for i, t in enumerate(range(0, CLIP_SECONDS, 10), 1):
            a, b = t + 1, t + 6
            out.append(f"{i}\n00:{a // 60:02d}:{a % 60:02d},000 --> 00:{b // 60:02d}:{b % 60:02d},000\n"
                       f"{text} at {t // 60}:{t % 60:02d}\n")
        return "\n".join(out)
    if not os.path.exists(os.path.join(media, "clip.srt")):
        with open(os.path.join(media, "clip.srt"), "w") as f:
            f.write(srt_text("Splice test subtitle"))
    if not os.path.exists(os.path.join(media, "external.srt")):
        with open(os.path.join(media, "external.srt"), "w") as f:
            f.write(srt_text("Splice external SRT"))
    if not os.path.exists(os.path.join(hls, "master.m3u8")):
        # The cues line up with the segments' MPEG-TS clock.
        pts = subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=start_time", "-of", "csv=p=0",
                              os.path.join(hls, "seg000.ts")], capture_output=True, text=True).stdout.strip()
        start = int(round(float(pts or "0") * 90000))
        with open(os.path.join(hls, "subs.vtt"), "w") as f:
            f.write(f"WEBVTT\nX-TIMESTAMP-MAP=MPEGTS:{start},LOCAL:00:00:00.000\n\n" + "\n".join(cue_lines("Splice test subtitle")))
        with open(os.path.join(hls, "subs.m3u8"), "w") as f:
            f.write(f"#EXTM3U\n#EXT-X-VERSION:3\n#EXT-X-TARGETDURATION:{CLIP_SECONDS}\n#EXT-X-MEDIA-SEQUENCE:0\n"
                    f"#EXT-X-PLAYLIST-TYPE:VOD\n#EXTINF:{CLIP_SECONDS}.0,\nsubs.vtt\n#EXT-X-ENDLIST\n")
        with open(os.path.join(hls, "master.m3u8"), "w") as f:
            f.write('#EXTM3U\n'
                    '#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID="subs",NAME="English",LANGUAGE="en",'
                    'DEFAULT=YES,AUTOSELECT=YES,URI="subs.m3u8"\n'
                    '#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720,SUBTITLES="subs"\n'
                    'main.m3u8\n')
    if not os.path.exists(os.path.join(hls, "master-nosubs.m3u8")):
        # A plain master: the server leaves the subtitle group out when the pick is a sidecar.
        with open(os.path.join(hls, "master-nosubs.m3u8"), "w") as f:
            f.write('#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=2000000,RESOLUTION=1280x720\nmain.m3u8\n')
    ass = os.path.join(media, "m13.ass")
    if not os.path.exists(ass):
        lines = ["[Script Info]", "ScriptType: v4.00+", "PlayResX: 1280", "PlayResY: 720", "",
                 "[V4+ Styles]",
                 "Format: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding",
                 "Style: Default,Arial,48,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,2,0,2,10,10,30,1", "",
                 "[Events]",
                 "Format: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text"]
        for t in range(0, CLIP_SECONDS, 10):
            a, b = t + 1, t + 6
            lines.append(f"Dialogue: 0,{a // 3600}:{a // 60 % 60:02d}:{a % 60:02d}.00,"
                         f"{b // 3600}:{b // 60 % 60:02d}:{b % 60:02d}.00,Default,,0,0,0,,"
                         f"{{\\i1}}Embedded ASS{{\\i0}} subtitle at {t // 60}:{t % 60:02d}")
        with open(ass, "w") as f:
            f.write("\n".join(lines) + "\n")
    sup = os.path.join(media, "m13.sup")
    if not os.path.exists(sup):
        # A minimal valid PGS (.sup) stream: a 32x16 white box shown for five seconds every
        # ten, so mpv can really select and decode the embedded PGS track.
        import struct
        def segment(pts, kind, payload):
            return b"PG" + struct.pack(">II", pts, pts) + bytes([kind]) + struct.pack(">H", len(payload)) + payload
        def epoch(start, end):
            w, h = 32, 16
            pcs = struct.pack(">HHBHBBBB", 1280, 720, 0x10, 0, 0x80, 0, 0, 1) + struct.pack(">HBBHH", 0, 0, 0, 100, 100)
            wds = struct.pack(">B", 1) + struct.pack(">BHHHH", 0, 100, 100, w, h)
            pds = struct.pack(">BB", 0, 0) + bytes([0, 0, 128, 128, 0]) + bytes([1, 235, 128, 128, 255])
            coded = bytes([1, w]) * h
            ods = (struct.pack(">HBB", 0, 0, 0xC0) + len(struct.pack(">HH", w, h) + coded).to_bytes(3, "big")
                   + struct.pack(">HH", w, h) + coded)
            return (segment(start, 0x16, pcs) + segment(start, 0x17, wds) + segment(start, 0x14, pds)
                    + segment(start, 0x15, ods) + segment(start, 0x80, b""))
        data = b"".join(epoch((t + 1) * 90000, (t + 6) * 90000) for t in range(0, CLIP_SECONDS, 10))
        with open(sup, "wb") as f:
            f.write(data)
    mkv = os.path.join(media, "m13.mkv")
    if not os.path.exists(mkv):
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y", "-i", clip, "-i", ass, "-i", sup,
            "-map", "0:v:0", "-map", "0:a:0", "-map", "1:s:0", "-map", "2:s:0", "-c", "copy",
            "-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English ASS",
            "-metadata:s:s:1", "language=eng", "-metadata:s:s:1", "title=English PGS", mkv], check=True)

    make_trickplay(media, clip)
    make_chapter_images(media, clip)
    make_multi_media(media)

def make_multi_media(media):
    """Two multi-track MKVs (English-first and Spanish-first) with full, forced and SDH English
    subtitles, used by Severance's episodes to exercise track matching across different indices."""
    if not shutil.which("ffmpeg"):
        return
    clip = os.path.join(media, "clip.mp4")
    if not os.path.exists(clip):
        return
    wanted = [(v, os.path.join(media, f"clip_multi_{v}.mkv")) for v in ("a", "b")]
    missing = [(v, p) for v, p in wanted if not os.path.exists(p)]
    if not missing:
        return
    print("dev-jellyfin: generating multi-track test clips…", flush=True)
    subs = {}
    for key, title in (("full", "English"), ("forced", "English (Forced)"), ("sdh", "English SDH")):
        path = os.path.join(media, f"sub_{key}.srt")
        if not os.path.exists(path):
            def stamp(sec):
                return f"{sec // 3600:02d}:{sec // 60 % 60:02d}:{sec % 60:02d},000"
            with open(path, "w") as f:
                f.write("\n".join(
                    f"{i + 1}\n{stamp(t)} --> {stamp(t + 5)}\n{title} at {t // 60}:{t % 60:02d}\n"
                    for i, t in enumerate(range(0, CLIP_SECONDS, 10))))
        subs[key] = path
    for variant, out in missing:
        part = out + ".part.mkv"
        if variant == "a":
            # video, audio eng, audio spa, sub full, sub forced, sub sdh
            maps = ["-map", "0:v", "-map", "0:a", "-map", "1:a", "-map", "2", "-map", "3", "-map", "4"]
            meta_a = ["-metadata:s:a:0", "language=eng", "-metadata:s:a:0", "title=English",
                      "-metadata:s:a:1", "language=spa", "-metadata:s:a:1", "title=Spanish"]
            meta_s = ["-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English",
                      "-metadata:s:s:1", "language=eng", "-metadata:s:s:1", "title=English (Forced)",
                      "-metadata:s:s:2", "language=eng", "-metadata:s:s:2", "title=English SDH"]
            disp = ["-disposition:a:0", "default", "-disposition:a:1", "0", "-disposition:s:0", "0",
                    "-disposition:s:1", "forced", "-disposition:s:2", "0"]
            sub_inputs = ["-i", subs["full"], "-i", subs["forced"], "-i", subs["sdh"]]
        else:
            # video, audio spa, audio eng, sub forced, sub full, sub sdh
            maps = ["-map", "0:v", "-map", "1:a", "-map", "0:a", "-map", "3", "-map", "2", "-map", "4"]
            meta_a = ["-metadata:s:a:0", "language=spa", "-metadata:s:a:0", "title=Spanish",
                      "-metadata:s:a:1", "language=eng", "-metadata:s:a:1", "title=English"]
            meta_s = ["-metadata:s:s:0", "language=eng", "-metadata:s:s:0", "title=English (Forced)",
                      "-metadata:s:s:1", "language=eng", "-metadata:s:s:1", "title=English",
                      "-metadata:s:s:2", "language=eng", "-metadata:s:s:2", "title=English SDH"]
            disp = ["-disposition:a:0", "0", "-disposition:a:1", "default", "-disposition:s:0", "forced",
                    "-disposition:s:1", "0", "-disposition:s:2", "0"]
            sub_inputs = ["-i", subs["full"], "-i", subs["forced"], "-i", subs["sdh"]]
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y",
            "-i", clip, "-f", "lavfi", "-i", f"sine=frequency=660:sample_rate=48000:duration={CLIP_SECONDS}",
            *sub_inputs, *maps,
            "-c:v", "copy", "-c:a", "aac", "-b:a", "64k", "-c:s", "srt",
            *meta_a, *meta_s, *disp, part], check=True)
        os.replace(part, out)

def make_trickplay(media, clip):
    """Generate the trickplay tile sheets from the sample clip (cached under --media)."""
    root = os.path.join(media, "trickplay")
    if all(os.path.exists(os.path.join(root, str(w), "0.jpg")) for w, _ in TRICKPLAY_WIDTHS):
        return
    if not shutil.which("ffmpeg"):
        return
    print("dev-jellyfin: generating trickplay sheets…", flush=True)
    cols, rows = TRICKPLAY_TILE
    for width, height in TRICKPLAY_WIDTHS:
        folder = os.path.join(root, str(width))
        os.makedirs(folder, exist_ok=True)
        subprocess.run([
            "ffmpeg", "-loglevel", "error", "-y", "-i", clip,
            "-vf", f"fps=1/{TRICKPLAY_INTERVAL},scale={width}:{height},tile={cols}x{rows}",
            "-q:v", "4", "-start_number", "0", os.path.join(folder, "%d.jpg"),
        ], check=True)

def make_chapter_images(media, clip):
    """A 320x180 still from the clip at each chapter's start."""
    folder = os.path.join(media, "chapters")
    need = [os.path.join(folder, f"{i}.jpg") for i in range(len(CHAPTERS))]
    if all(os.path.exists(f) for f in need):
        return
    if not shutil.which("ffmpeg"):
        return
    print("dev-jellyfin: generating chapter thumbnails…", flush=True)
    os.makedirs(folder, exist_ok=True)
    subprocess.run([
        "ffmpeg", "-loglevel", "error", "-y", "-i", clip,
        "-vf", "fps=1/60,scale=320:180", "-frames:v", str(len(CHAPTERS)),
        "-q:v", "4", "-start_number", "0", os.path.join(folder, "%d.jpg"),
    ], check=True)

def chapters_meta(item_id):
    return [
        {"StartPositionTicks": start * 10_000_000, "Name": name,
         "ImageTag": f"{item_id}-ch{i}", "IndexNumber": i}
        for i, (name, start) in enumerate(CHAPTERS)
    ]

def trickplay_meta(item_id):
    cols, rows = TRICKPLAY_TILE
    count = CLIP_SECONDS // TRICKPLAY_INTERVAL
    return {
        item_id: {
            str(width): {
                "Width": width, "Height": height,
                "TileWidth": cols, "TileHeight": rows,
                "ThumbnailCount": count, "Interval": TRICKPLAY_INTERVAL * 1000,
                "Bandwidth": 0,
            }
            for width, height in TRICKPLAY_WIDTHS
        }
    }

def add_fields(out, item_id, query):
    """Jellyfin returns Chapters/Trickplay only when the request asks for them."""
    raw = next((v[0] for k, v in query.items() if k.lower() == "fields"), "")
    fields = {f.strip().lower() for f in raw.split(",") if f.strip()}
    if "chapters" in fields:
        out["Chapters"] = chapters_meta(item_id)
    if "trickplay" in fields:
        out["Trickplay"] = trickplay_meta(item_id)
    if "mediastreams" in fields and (item_id == "m13" or item_id in DOWNLOADED_SUBS):
        out["MediaStreams"] = item_streams(item_id)
    return out

def direct_plays(profile, container):
    """Whether the client's DeviceProfile direct plays an H.264/AAC file in `container`."""
    for p in (profile or {}).get("DirectPlayProfiles") or []:
        if p.get("Type", "Video") != "Video":
            continue
        containers = (p.get("Container") or "").split(",")
        video = (p.get("VideoCodec") or "h264").split(",")
        audio = (p.get("AudioCodec") or "aac").split(",")
        if container in containers and "h264" in video and "aac" in audio:
            return True
    return False

SESSIONS = [0]

def is_text_format(fmt):
    """Jellyfin's MediaStream.IsTextFormat: microdvd is text; pgs/dvd/vob/sup/sub aren't."""
    codec = (fmt or "").lower()
    return ("microdvd" in codec) or (
        "pgs" not in codec and "dvdsub" not in codec and "vobsub" not in codec
        and "dvbsub" not in codec and codec not in ("sup", "sub"))

def can_convert_subtitle(stream, to_codec):
    """Jellyfin's MediaStream.SupportsSubtitleConversionTo (text only, not from/to ASS/SSA)."""
    codec = (stream.get("Codec") or "").lower()
    to = (to_codec or "").lower()
    return bool(stream.get("IsTextSubtitleStream")) and codec not in ("ass", "ssa") and to not in ("ass", "ssa")

def contains_container(profile_containers, output_container):
    if not profile_containers or not output_container:
        return True
    inputs = [c.strip().lower() for c in output_container.split(",") if c.strip()]
    profs = [c.strip().lower() for c in profile_containers.split(",") if c.strip()]
    return any(i in profs for i in inputs) or (not profs)

def embed_supported(container):
    parts = [c.strip().lower() for c in (container or "").split(",") if c.strip()]
    if any(p in ("ts", "mpegts", "mp4") for p in parts):
        return False
    return any(p in ("mkv", "matroska") for p in parts)

def get_subtitle_profile(profiles, stream, play_method, output_container, sub_protocol):
    """StreamBuilder.GetSubtitleProfile: Embed, then External/Hls (exact then converted), else Encode."""
    profiles = profiles or []
    codec = (stream.get("Codec") or "").lower()
    is_text = bool(stream.get("IsTextSubtitleStream"))
    is_external_file = bool(stream.get("IsExternal"))
    # CanConsiderEmbedSubtitle
    if is_external_file:
        can_embed = play_method == "Transcode" and sub_protocol != "hls" and embed_supported(output_container)
    else:
        can_embed = play_method != "Transcode" or sub_protocol != "hls"
    if can_embed:
        for p in profiles:
            if (p.get("Method") or "").lower() != "embed" or not contains_container(p.get("Container"), output_container):
                continue
            if play_method == "Transcode" and not embed_supported(output_container):
                continue
            fmt = p.get("Format") or ""
            if is_text == is_text_format(fmt) and fmt.lower() == codec:
                return "Embed", fmt
        for p in profiles:
            if (p.get("Method") or "").lower() != "embed" or not contains_container(p.get("Container"), output_container):
                continue
            if play_method == "Transcode" and not embed_supported(output_container):
                continue
            fmt = p.get("Format") or ""
            if can_convert_subtitle(stream, fmt):
                return "Embed", fmt
    # GetExternalSubtitleProfile with allowConversion false, then true.
    for allow_conversion in (False, True):
        for p in profiles:
            method = p.get("Method") or ""
            ml = method.lower()
            if ml not in ("external", "hls"):
                continue
            if ml == "hls" and play_method != "Transcode":
                continue
            fmt = p.get("Format") or ""
            if ml == "external":
                if is_text != is_text_format(fmt):
                    continue
            elif not is_text:
                continue
            if fmt.lower() == codec:
                return method, fmt
            if not allow_conversion:
                continue
            if (is_text and stream.get("SupportsExternalStream", True)
                    and can_convert_subtitle(stream, fmt)):
                return method, fmt
    return "Encode", stream.get("Codec") or ""

def m13_base_streams():
    """m13's realistic Jellyfin stream order: sidecar subtitles first, then video/audio and the
    embedded tracks, so adding another sidecar shifts every later index."""
    return [
        {"Index": 0, "Type": "Subtitle", "Codec": "subrip", "Language": "eng", "Title": "English (external SRT)",
         "IsTextSubtitleStream": True, "IsExternal": True, "SupportsExternalStream": True,
         "Path": "/media/m13.eng.srt", "_file": "external.srt"},
        {"Index": 1, "Type": "Video", "Codec": "h264", "Width": 1280, "Height": 720, "IsDefault": True},
        {"Index": 2, "Type": "Audio", "Codec": "aac", "Channels": 2, "Language": "eng", "IsDefault": True},
        {"Index": 3, "Type": "Subtitle", "Codec": "ass", "Language": "eng", "Title": "English ASS",
         "IsTextSubtitleStream": True, "IsExternal": False, "_file": "m13.ass"},
        {"Index": 4, "Type": "Subtitle", "Codec": "pgssub", "Language": "eng", "Title": "English PGS",
         "IsTextSubtitleStream": False, "IsExternal": False, "_file": "m13.sup"},
    ]

def base_streams(item_id):
    if item_id == "m13":
        return m13_base_streams()
    if item_id in MULTI_ITEMS:
        return multi_streams(item_id)
    return [
        {"Index": 0, "Type": "Video", "Codec": "h264", "Width": 1280, "Height": 720, "IsDefault": True},
        {"Index": 1, "Type": "Audio", "Codec": "aac", "Channels": 2, "Language": "eng", "IsDefault": True},
        {"Index": 2, "Type": "Subtitle", "Codec": "subrip", "Language": "eng", "Title": "English",
         "IsTextSubtitleStream": True, "IsExternal": True, "SupportsExternalStream": True},
    ]

def item_streams(item_id, include_private=False):
    """The item's media streams with any remote-search subtitle the delay has released."""
    streams = [dict(s) for s in base_streams(item_id)]
    with LOCK:
        extras = [dict(e["stream"]) for e in DOWNLOADED_SUBS.get(item_id, [])
                  if time.time() >= e["show_at"]]
    if extras:
        # Jellyfin lists sidecar subtitles before the media's own streams.
        prefix = 0
        while prefix < len(streams) and streams[prefix].get("Type") == "Subtitle" and streams[prefix].get("IsExternal"):
            prefix += 1
        streams = streams[:prefix] + extras + streams[prefix:]
    for i, st in enumerate(streams):
        st["Index"] = i
    if not include_private:
        for st in streams:
            for key in [k for k in st if k.startswith("_")]:
                del st[key]
    return streams

def srt_text_for_download(text):
    out = []
    for i, t in enumerate(range(0, CLIP_SECONDS, 10), 1):
        a, b = t + 1, t + 6
        out.append(f"{i}\n00:{a // 60:02d}:{a % 60:02d},000 --> 00:{b // 60:02d}:{b % 60:02d},000\n{text} at {t // 60}:{t % 60:02d}\n")
    return "\n".join(out)

def remote_subtitle_results(lang, perfect_only):
    all_results = [
        {"Id": "srt-eng-101", "Name": "Subtitle Test (2024) 1080p WEB-DL", "ProviderName": "Open Subtitles",
         "Format": "srt", "DownloadCount": 48231, "CommunityRating": 8.6, "IsHashMatch": True,
         "HearingImpaired": False, "Forced": False},
        {"Id": "srt-eng-102", "Name": "Subtitle Test (2024) 1080p BluRay", "ProviderName": "Open Subtitles",
         "Format": "srt", "DownloadCount": 12450, "CommunityRating": 7.9, "IsHashMatch": False,
         "HearingImpaired": True, "Forced": False},
        {"Id": "ass-eng-103", "Name": "Subtitle Test (2024) Forced", "ProviderName": "Subtitlecat",
         "Format": "ass", "DownloadCount": 980, "CommunityRating": 6.8, "IsHashMatch": False,
         "HearingImpaired": False, "Forced": True},
    ]
    return [r for r in all_results if not perfect_only or r["IsHashMatch"]]

def schedule_downloaded_subtitle(item_id, subtitle_id):
    with LOCK:
        existing = DOWNLOADED_SUBS.setdefault(item_id, [])
        count = len(existing)
    filename = f"downloaded-{re.sub(r'[^A-Za-z0-9]+', '_', item_id)}-{count}.srt"
    if MEDIA:
        os.makedirs(MEDIA, exist_ok=True)
        with open(os.path.join(MEDIA, filename), "w") as f:
            f.write(srt_text_for_download(f"Splice downloaded subtitle ({subtitle_id})"))
    stream = {
        "Index": 0, "Type": "Subtitle", "Codec": "subrip", "Language": "eng", "Title": None,
        "IsTextSubtitleStream": True, "IsExternal": True, "SupportsExternalStream": True,
        "IsHearingImpaired": False, "IsForced": False,
        "Path": f"/media/{item_id}.eng.srt", "_file": filename, "_id": subtitle_id,
    }
    with LOCK:
        DOWNLOADED_SUBS.setdefault(item_id, []).append({
            "show_at": time.time() + SUBTITLE_DOWNLOAD_DELAY,
            "stream": stream,
        })
    print(f"subtitle-download {item_id} id={subtitle_id} scheduled in {SUBTITLE_DOWNLOAD_DELAY:.2f}s -> {filename}", flush=True)

def playback_info(item_id, body):
    x = find(item_id)
    if not x or x["Type"] not in ("Movie", "Episode"):
        return {"MediaSources": [], "PlaySessionId": "dev"}
    with LOCK:
        SESSIONS[0] += 1
        session = f"dev-{SESSIONS[0]}"
    multi = item_id in MULTI_ITEMS
    mkv = multi or item_id in MKV_ITEMS
    container = "mkv" if mkv else "mov,mp4,m4a,3gp,3g2,mj2"
    profile = body.get("DeviceProfile") or {}
    direct = direct_plays(profile, "mkv" if mkv else "mp4")
    max_bitrate = body.get("MaxStreamingBitrate") or 0
    if x.get("Bitrate") and max_bitrate and x["Bitrate"] > max_bitrate:
        direct = False
    clip = os.path.join(MEDIA or "", "clip.mp4")
    if item_id == "m13":
        media_file = os.path.join(MEDIA or "", "m13.mkv")
    elif multi:
        media_file = os.path.join(MEDIA or "", multi_file(item_id))
    else:
        media_file = clip
    streams = item_streams(item_id)
    source = {
        "Id": item_id, "Name": x["Name"], "Container": container, "Protocol": "File",
        "RunTimeTicks": CLIP_TICKS, "Size": int((os.path.getsize(media_file) if os.path.exists(media_file) else 0) * SIZE_SCALE),
        "SupportsDirectPlay": direct, "SupportsDirectStream": direct, "SupportsTranscoding": True,
        "MediaStreams": streams,
    }
    explicit_audio = body.get("AudioStreamIndex")
    if multi:
        # The user's Jellyfin preferences: English audio, and for transcode-only clients English
        # full subtitles. Explicit stream indices from the client win.
        source["DefaultAudioStreamIndex"] = explicit_audio if explicit_audio is not None else multi_default_audio(item_id)
    elif explicit_audio is not None:
        source["DefaultAudioStreamIndex"] = explicit_audio
    play_method = "DirectPlay" if direct else "Transcode"
    output_container = container if direct else "ts"
    sub_protocol = None if direct else "hls"
    explicit_sub = body.get("SubtitleStreamIndex")
    if explicit_sub is not None:
        selected_sub = explicit_sub if explicit_sub >= 0 else None
    elif multi:
        selected_sub = None if direct else multi_full_sub(item_id)
    elif item_id == "m13":
        selected_sub = 0  # external SRT
    elif not direct:
        selected_sub = 2
    else:
        selected_sub = None
    deliveries = {}
    for s in streams:
        if s["Type"] != "Subtitle":
            continue
        method, fmt = get_subtitle_profile(profile.get("SubtitleProfiles") or [], s, play_method,
                                           output_container, sub_protocol)
        s["DeliveryMethod"] = method
        if method == "External":
            s["DeliveryUrl"] = (f"/Videos/{item_id}/{item_id}/Subtitles/{s['Index']}/0/"
                                f"Stream.{fmt}?ApiKey=dev-token")
        deliveries[s["Index"]] = method
    if selected_sub is not None:
        source["DefaultSubtitleStreamIndex"] = selected_sub
    if not direct:
        selected_method = deliveries.get(selected_sub)
        master = "master-nosubs.m3u8" if selected_method in (None, "External") else "master.m3u8"
        source["TranscodingUrl"] = (f"/videos/{item_id}/{master}?MediaSourceId={item_id}"
                                    f"&PlaySessionId={session}&VideoCodec=h264&AudioCodec=aac&api_key=dev-token")
        source["TranscodingSubProtocol"] = "hls"
    start = (body.get("StartTimeTicks") or 0) / 1e7
    subs = ",".join(f"{i}:{m}" for i, m in deliveries.items())
    print(f"PlaybackInfo {item_id} container={container.split(',')[0]} -> "
          f"{'DirectPlay' if direct else 'Transcode (HLS)'} start={start:.1f}s "
          f"selected_sub={selected_sub} [{subs}] session={session} "
          f"audio={source.get('DefaultAudioStreamIndex')} sub={source.get('DefaultSubtitleStreamIndex')}", flush=True)
    return {"MediaSources": [source], "PlaySessionId": session}


# ── SyncPlay fixture ─────────────────────────────────────────────────────────────────────────
# Enough of Jellyfin's SyncPlay manager (groups, states, scheduled commands, websocket group
# updates, /GetUtcTime, session messages) to exercise Splice's Watch Together transport and UI
# against a local server. Mirrors the state transitions in Emby.Server.Implementations/SyncPlay.

import uuid
import hashlib
import base64

WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11"
SYNC_LOCK = threading.RLock()
SYNC = {
    "groups": {},       # group id -> group dict
    "sessions": {},     # session id -> session dict
    "ws": {},           # session id -> list of WSConn
    "events": [],       # server-visible log
    "requests": [],     # request log
}

def sync_now_ms():
    return time.time() * 1000.0

def sync_iso(ms):
    t = ms / 1000.0
    return time.strftime("%Y-%m-%dT%H:%M:%S", time.gmtime(t)) + ".%03dZ" % int(ms % 1000)

def sync_log(kind, **kw):
    item = {"kind": kind, "t": sync_now_ms()}
    item.update(kw)
    with SYNC_LOCK:
        SYNC["events"].append(item)
        if len(SYNC["events"]) > 5000:
            del SYNC["events"][:1000]
    print(f"SYNC {kind} {kw}", flush=True)

def sync_item_meta(item_id):
    m = next((x for x in MOVIES if x["Id"] == item_id), None)
    if m:
        return {"Id": item_id, "Name": m["Name"], "Type": "Movie"}
    s = next((x for x in SERIES if x["Id"] == item_id), None)
    if s:
        return {"Id": item_id, "Name": s["Name"], "Type": "Series"}
    for sid, eps in ALL_EPISODES.items():
        for e in eps:
            if e["Id"] == item_id:
                return {"Id": item_id, "Name": e["Name"], "Type": "Episode",
                        "SeriesName": e.get("SeriesName") or next((x["Name"] for x in SERIES if x["Id"] == sid), ""),
                        "ParentIndexNumber": e.get("ParentIndexNumber"), "IndexNumber": e.get("IndexNumber")}
    return {"Id": item_id, "Name": item_id, "Type": "Video"}

def sync_auth(handler, query=None):
    auth = handler.headers.get("Authorization") or ""
    m = re.search(r'DeviceId="([^"]*)"', auth)
    device = m.group(1) if m else ""
    t = re.search(r'Token="([^"]*)"', auth)
    token = t.group(1) if t else ""
    if query:
        device = device or (query.get("deviceId") or [""])[0]
        token = token or (query.get("api_key") or [""])[0]
    if not device:
        device = "sess-" + uuid.uuid4().hex[:6]
    if not token:
        token = "dev-token"
    if "sam" in token:
        user_id, user_name = "u2", "sam"
    elif "riley" in token:
        user_id, user_name = "u3", "riley"
    else:
        user_id, user_name = "u1", "leo"
    return device, token, user_id, user_name

def sync_ensure_session(device, token, user_id, user_name):
    sid = "sess-" + device
    s = SYNC["sessions"].get(sid)
    if not s:
        s = {"id": sid, "device_id": device, "token": token, "user_id": user_id,
             "user_name": user_name, "group_id": None, "buffering": False,
             "ignore_wait": False, "ping": 500, "item_id": None}
        SYNC["sessions"][sid] = s
    return s

def sync_group_info(g):
    with SYNC_LOCK:
        names = []
        for sid in g["participants"]:
            s = SYNC["sessions"].get(sid)
            if s and s["user_name"] not in names:
                names.append(s["user_name"])
        return {"GroupId": g["id"], "GroupName": g["name"], "State": g["state"],
                "Participants": names, "LastUpdatedAt": sync_iso(sync_now_ms())}

def sync_current_ticks(g, now):
    if g["state"] == "Playing":
        return g["anchor_pos"] + int(max(0.0, now - g["anchor_when"]) * 10000.0)
    return g["anchor_pos"]

def sync_queue_update(g, reason, now, start_ticks=None):
    if start_ticks is None:
        start_ticks = sync_current_ticks(g, now)
    return {"Reason": reason, "LastUpdate": sync_iso(g["last_change"]),
            "Playlist": g["queue"], "PlayingItemIndex": g["playing_index"],
            "StartPositionTicks": start_ticks, "IsPlaying": g["state"] == "Playing",
            "ShuffleMode": "Sorted", "RepeatMode": "RepeatNone"}

def sync_ws_send(sid, obj):
    data = json.dumps(obj).encode()
    with SYNC_LOCK:
        conns = list(SYNC["ws"].get(sid, []))
    for c in conns:
        try:
            c.send_text(data)
        except Exception:
            pass

def sync_send_group_update(g, ty, data, only=None, source="server"):
    msg = {"MessageType": "SyncPlayGroupUpdate", "MessageId": str(uuid.uuid4()),
           "Data": {"GroupId": g["id"], "Type": ty, "Data": data}}
    targets = [only] if only else list(g["participants"])
    for sid in targets:
        sync_ws_send(sid, msg)
    sync_log("group_update", group=g["id"], type=ty, state=g["state"], targets=targets)

def sync_send_command(g, command, when_ms, pos_ticks, targets):
    g["emitted"] = max(g.get("emitted", 0.0) + 1.0, sync_now_ms())
    msg = {"MessageType": "SyncPlayCommand", "MessageId": str(uuid.uuid4()),
           "Data": {"GroupId": g["id"], "PlaylistItemId": g.get("playlist_item_id", ""),
                    "When": sync_iso(when_ms), "PositionTicks": pos_ticks,
                    "Command": command, "EmittedAt": sync_iso(g["emitted"])}}
    for sid in targets:
        sync_ws_send(sid, msg)
    sync_log("command", group=g["id"], command=command, targets=targets,
             when=round(when_ms), pos=pos_ticks)

def sync_set_state(g, state, reason, now):
    if g["state"] != state:
        sync_log("state", group=g["id"], prev=g["state"], state=state, reason=reason, t=round(now))
        g["state"] = state
    else:
        g["state"] = state

def sync_make_queue(g, item_ids, playing_index, start_ticks, now):
    g["queue"] = [{"ItemId": it, "PlaylistItemId": str(uuid.uuid4())} for it in item_ids]
    g["playing_index"] = max(0, min(playing_index, len(g["queue"]) - 1)) if g["queue"] else 0
    if g["queue"]:
        g["playlist_item_id"] = g["queue"][g["playing_index"]]["PlaylistItemId"]
    else:
        g["playlist_item_id"] = ""
    g["anchor_pos"] = start_ticks
    g["anchor_when"] = now
    g["last_change"] = now

def sync_notify_playing(g):
    with SYNC_LOCK:
        item_id = g["queue"][g["playing_index"]]["ItemId"] if g["queue"] else None
        for sid in g["participants"]:
            s = SYNC["sessions"].get(sid)
            if s:
                s["item_id"] = item_id

def sync_group_delay(g):
    highest = max((SYNC["sessions"].get(sid, {}).get("ping", 500) for sid in g["participants"]), default=500)
    return max(highest * 2, 500) / 1000.0 * 1000.0

def sync_group_of_session(sid):
    s = SYNC["sessions"].get(sid)
    if not s or not s.get("group_id"):
        return None
    return SYNC["groups"].get(s["group_id"])

def sync_new_group(handler, query, s, body):
    name = str(body.get("GroupName") or "Watch Party")[:200]
    now = sync_now_ms()
    gid = str(uuid.uuid4())
    g = {"id": gid, "name": name, "state": "Idle", "participants": [s["id"]],
         "queue": [], "playing_index": 0, "playlist_item_id": "", "anchor_pos": 0,
         "anchor_when": now, "last_change": now, "resume_playing": True,
         "position_jumped": False, "emitted": now}
    SYNC["groups"][gid] = g
    s["group_id"] = gid
    s["buffering"] = False
    sync_log("create", group=gid, user=s["user_name"], session=s["id"])
    sync_send_group_update(g, "GroupJoined", sync_group_info(g), only=s["id"])
    if g["state"] == "Idle":
        sync_send_command(g, "Stop", now, 0, [s["id"]])
    return sync_group_info(g)

def sync_join_group(handler, query, s, body):
    gid = str(body.get("GroupId") or "")
    now = sync_now_ms()
    g = SYNC["groups"].get(gid)
    if not g:
        msg = {"MessageType": "SyncPlayGroupUpdate", "MessageId": str(uuid.uuid4()),
               "Data": {"GroupId": gid, "Type": "GroupDoesNotExist", "Data": ""}}
        sync_ws_send(s["id"], msg)
        sync_log("join_missing", group=gid, session=s["id"])
        return None
    old = s.get("group_id")
    if old and old != gid and old in SYNC["groups"]:
        sync_leave_group(handler, query, s, {})
    if s["id"] not in g["participants"]:
        g["participants"].append(s["id"])
    s["group_id"] = gid
    s["buffering"] = False
    sync_log("join", group=gid, user=s["user_name"], session=s["id"])
    sync_send_group_update(g, "GroupJoined", sync_group_info(g), only=s["id"])
    others = [x for x in g["participants"] if x != s["id"]]
    for other in others:
        sync_send_group_update(g, "UserJoined", s["user_name"], only=other)
    if g["state"] in ("Playing", "Paused", "Waiting"):
        prev = g["state"]
        if prev == "Playing":
            g["resume_playing"] = True
            g["anchor_pos"] = sync_current_ticks(g, now)
            g["anchor_when"] = now
        sync_set_state(g, "Waiting", "Join", now)
        sync_notify_playing(g)
        sync_send_group_update(g, "PlayQueue", sync_queue_update(g, "NewPlaylist", now, g["anchor_pos"]), only=s["id"])
        s["buffering"] = True
        ready = [x for x in g["participants"] if not SYNC["sessions"].get(x, {}).get("buffering")]
        if ready:
            sync_send_command(g, "Pause", now, g["anchor_pos"], ready)
    else:
        sync_send_command(g, "Stop", now, 0, [s["id"]])
    return None

def sync_leave_group(handler, query, s, body):
    now = sync_now_ms()
    gid = s.get("group_id")
    if not gid or gid not in SYNC["groups"]:
        msg = {"MessageType": "SyncPlayGroupUpdate", "MessageId": str(uuid.uuid4()),
               "Data": {"GroupId": "", "Type": "NotInGroup", "Data": ""}}
        sync_ws_send(s["id"], msg)
        return None
    g = SYNC["groups"][gid]
    was_buffering = s.get("buffering", False)
    if s["id"] in g["participants"]:
        g["participants"].remove(s["id"])
    s["group_id"] = None
    s["buffering"] = False
    sync_log("leave", group=gid, user=s["user_name"], session=s["id"], remaining=len(g["participants"]))
    sync_send_group_update(g, "GroupLeft", gid, only=s["id"])
    if g["participants"]:
        sync_send_group_update(g, "UserLeft", s["user_name"], only=None)
    if not g["participants"]:
        SYNC["groups"].pop(gid, None)
        sync_log("group_empty", group=gid)
        return None
    if g["state"] == "Waiting" and was_buffering:
        still = any(SYNC["sessions"].get(x, {}).get("buffering") and not SYNC["sessions"].get(x, {}).get("ignore_wait") for x in g["participants"])
        if not still:
            if g["resume_playing"]:
                delay = sync_group_delay(g)
                g["anchor_when"] = now + delay
                g["anchor_pos"] = sync_current_ticks(g, now)
                sync_set_state(g, "Playing", "Leave", now)
                sync_send_command(g, "Unpause", g["anchor_when"], g["anchor_pos"], list(g["participants"]))
                sync_send_group_update(g, "StateUpdate", {"State": "Playing", "Reason": "Unpause"}, only=None)
            else:
                sync_set_state(g, "Paused", "Leave", now)
                sync_send_group_update(g, "StateUpdate", {"State": "Paused", "Reason": "Ready"}, only=None)
    return None

def sync_ready(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        msg = {"MessageType": "SyncPlayGroupUpdate", "MessageId": str(uuid.uuid4()),
               "Data": {"GroupId": "", "Type": "NotInGroup", "Data": ""}}
        sync_ws_send(s["id"], msg)
        return None
    pid = body.get("PlaylistItemId")
    if pid and g.get("playlist_item_id") and pid.lower() != g["playlist_item_id"].lower():
        sync_send_group_update(g, "PlayQueue", sync_queue_update(g, "SetCurrentItem", now), only=s["id"])
        s["buffering"] = True
        return None
    req_ticks = int(body.get("PositionTicks") or 0)
    sync_log("ready", group=g["id"], session=s["id"], state=g["state"], ticks=req_ticks, playing=bool(body.get("IsPlaying")))
    if g["state"] == "Waiting":
        s["buffering"] = False
        remaining = [x for x in g["participants"] if SYNC["sessions"].get(x, {}).get("buffering") and not SYNC["sessions"].get(x, {}).get("ignore_wait")]
        if remaining:
            # Tell the ready client to stay paused until the others catch up.
            sync_send_command(g, "Pause", now + sync_group_delay(g), g["anchor_pos"], [s["id"]])
            return None
        # Everyone is ready.
        if g["resume_playing"]:
            delay = sync_group_delay(g)
            g["anchor_pos"] = sync_current_ticks(g, now)
            g["anchor_when"] = now + delay
            sync_set_state(g, "Playing", "Ready", now)
            sync_send_command(g, "Unpause", g["anchor_when"], g["anchor_pos"], list(g["participants"]))
            sync_send_group_update(g, "StateUpdate", {"State": "Playing", "Reason": "Ready"}, only=None)
        else:
            sync_set_state(g, "Paused", "Ready", now)
            sync_send_command(g, "Pause", now, g["anchor_pos"], list(g["participants"]))
            sync_send_group_update(g, "StateUpdate", {"State": "Paused", "Reason": "Ready"}, only=None)
    elif g["state"] == "Playing":
        # Jellyfin's PlayingGroupState.Ready: resend the current Unpause to this session.
        sync_send_command(g, "Unpause", g["anchor_when"], g["anchor_pos"], [s["id"]])
    elif g["state"] == "Paused":
        sync_send_command(g, "Pause", now, g["anchor_pos"], [s["id"]])
    return None

def sync_buffering(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        return None
    pid = body.get("PlaylistItemId")
    if pid and g.get("playlist_item_id") and pid.lower() != g["playlist_item_id"].lower():
        sync_send_group_update(g, "PlayQueue", sync_queue_update(g, "SetCurrentItem", now), only=s["id"])
        s["buffering"] = True
        return None
    sync_log("buffering", group=g["id"], session=s["id"], state=g["state"], ticks=int(body.get("PositionTicks") or 0))
    if g["state"] == "Playing":
        g["resume_playing"] = True
        g["anchor_pos"] = sync_current_ticks(g, now)
        g["anchor_when"] = now
        s["buffering"] = True
        sync_set_state(g, "Waiting", "Buffer", now)
        ready = [x for x in g["participants"] if not SYNC["sessions"].get(x, {}).get("buffering")]
        if ready:
            sync_send_command(g, "Pause", now, g["anchor_pos"], ready)
        sync_send_group_update(g, "StateUpdate", {"State": "Waiting", "Reason": "Buffer"}, only=None)
    elif g["state"] == "Paused":
        s["buffering"] = True
        sync_send_command(g, "Pause", now, g["anchor_pos"], [s["id"]])
    elif g["state"] == "Waiting":
        s["buffering"] = True
        if not g["resume_playing"]:
            sync_send_command(g, "Pause", now, g["anchor_pos"], [s["id"]])
        sync_send_group_update(g, "StateUpdate", {"State": "Waiting", "Reason": "Buffer"}, only=None)
    return None

def sync_pause(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        sync_ws_send(s["id"], {"MessageType": "SyncPlayGroupUpdate", "MessageId": str(uuid.uuid4()),
                               "Data": {"GroupId": "", "Type": "NotInGroup", "Data": ""}})
        return None
    sync_log("request_pause", group=g["id"], session=s["id"], state=g["state"])
    if g["state"] == "Playing":
        g["anchor_pos"] = sync_current_ticks(g, now)
        g["anchor_when"] = now
        sync_set_state(g, "Paused", "Pause", now)
        sync_send_command(g, "Pause", now, g["anchor_pos"], list(g["participants"]))
        sync_send_group_update(g, "StateUpdate", {"State": "Paused", "Reason": "Pause"}, only=None)
    elif g["state"] == "Paused":
        sync_send_command(g, "Pause", now, g["anchor_pos"], [s["id"]])
    elif g["state"] == "Waiting":
        g["resume_playing"] = False
        sync_send_group_update(g, "StateUpdate", {"State": "Waiting", "Reason": "Pause"}, only=None)
    else:
        sync_send_command(g, "Stop", now, 0, [s["id"]])
    return None

def sync_unpause(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        sync_ws_send(s["id"], {"MessageType": "SyncPlayGroupUpdate", "MessageId": str(uuid.uuid4()),
                               "Data": {"GroupId": "", "Type": "NotInGroup", "Data": ""}})
        return None
    sync_log("request_unpause", group=g["id"], session=s["id"], state=g["state"])
    if g["state"] == "Paused":
        delay = sync_group_delay(g)
        g["anchor_when"] = now + delay
        g["anchor_pos"] = g["anchor_pos"]
        sync_set_state(g, "Playing", "Unpause", now)
        sync_send_command(g, "Unpause", g["anchor_when"], g["anchor_pos"], list(g["participants"]))
        sync_send_group_update(g, "StateUpdate", {"State": "Playing", "Reason": "Unpause"}, only=None)
    elif g["state"] == "Waiting":
        if g["resume_playing"]:
            # Force playback, ignoring waiting sessions.
            for sid in g["participants"]:
                SYNC["sessions"][sid]["buffering"] = False
            delay = sync_group_delay(g)
            g["anchor_when"] = now + delay
            g["anchor_pos"] = g["anchor_pos"]
            sync_set_state(g, "Playing", "Unpause", now)
            sync_send_command(g, "Unpause", g["anchor_when"], g["anchor_pos"], list(g["participants"]))
            sync_send_group_update(g, "StateUpdate", {"State": "Playing", "Reason": "Unpause"}, only=None)
        else:
            g["resume_playing"] = True
            sync_send_group_update(g, "StateUpdate", {"State": "Waiting", "Reason": "Unpause"}, only=None)
    elif g["state"] == "Playing":
        sync_send_command(g, "Unpause", g["anchor_when"], g["anchor_pos"], [s["id"]])
    else:
        # Idle: restart the current item and enter Waiting.
        if g["queue"]:
            g["anchor_pos"] = 0
            g["anchor_when"] = now
            g["resume_playing"] = True
            sync_set_state(g, "Waiting", "Unpause", now)
            sync_send_group_update(g, "PlayQueue", sync_queue_update(g, "NewPlaylist", now, 0), only=None)
            for sid in g["participants"]:
                SYNC["sessions"][sid]["buffering"] = True
    return None

def sync_seek(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        return None
    ticks = max(0, int(body.get("PositionTicks") or 0))
    prev = g["state"]
    g["resume_playing"] = prev == "Playing"
    g["anchor_pos"] = ticks
    g["anchor_when"] = now
    g["position_jumped"] = True
    sync_log("request_seek", group=g["id"], session=s["id"], state=prev, ticks=ticks)
    sync_set_state(g, "Waiting", "Seek", now)
    sync_send_command(g, "Seek", now, ticks, list(g["participants"]))
    for sid in g["participants"]:
        SYNC["sessions"][sid]["buffering"] = True
    sync_send_group_update(g, "StateUpdate", {"State": "Waiting", "Reason": "Seek"}, only=None)
    return None

def sync_stop(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        return None
    sync_log("request_stop", group=g["id"], session=s["id"], state=g["state"])
    sync_set_state(g, "Idle", "Stop", now)
    sync_send_command(g, "Stop", now, 0, list(g["participants"]))
    sync_send_group_update(g, "StateUpdate", {"State": "Idle", "Reason": "Stop"}, only=None)
    return None

def sync_set_new_queue(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        return None
    items = [str(x) for x in (body.get("PlayingQueue") or [])]
    pos = int(body.get("PlayingItemPosition") or 0)
    start = int(body.get("StartPositionTicks") or 0)
    prev = g["state"]
    sync_log("request_queue", group=g["id"], session=s["id"], items=items, start=start, prev=prev)
    sync_make_queue(g, items, pos, start, now)
    g["resume_playing"] = True
    sync_set_state(g, "Waiting", "Play", now)
    sync_notify_playing(g)
    sync_send_group_update(g, "PlayQueue", sync_queue_update(g, "NewPlaylist", now, start), only=None)
    for sid in g["participants"]:
        SYNC["sessions"][sid]["buffering"] = True
    return None

def sync_set_ignore_wait(handler, query, s, body):
    s["ignore_wait"] = bool(body.get("IgnoreWait"))
    sync_log("request_ignore_wait", session=s["id"], ignore=s["ignore_wait"])
    return None

def sync_ping(handler, query, s, body):
    try:
        s["ping"] = max(0, min(10000, int(body.get("Ping") or 0)))
    except Exception:
        pass
    return None

def sync_set_playlist_item(handler, query, s, body):
    now = sync_now_ms()
    g = sync_group_of_session(s["id"])
    if not g:
        return None
    pid = body.get("PlaylistItemId")
    idx = next((i for i, it in enumerate(g["queue"]) if it["PlaylistItemId"].lower() == str(pid).lower()), None)
    if idx is None:
        return None
    g["playing_index"] = idx
    g["playlist_item_id"] = g["queue"][idx]["PlaylistItemId"]
    g["anchor_pos"] = 0
    g["anchor_when"] = now
    g["resume_playing"] = True
    sync_set_state(g, "Waiting", "SetPlaylistItem", now)
    sync_notify_playing(g)
    sync_send_group_update(g, "PlayQueue", sync_queue_update(g, "SetCurrentItem", now, 0), only=None)
    for sid in g["participants"]:
        SYNC["sessions"][sid]["buffering"] = True
    return None

def sync_sessions_list():
    with SYNC_LOCK:
        out = []
        now = sync_now_ms()
        for s in SYNC["sessions"].values():
            g = SYNC["groups"].get(s.get("group_id")) if s.get("group_id") else None
            item = None
            if g and g["queue"]:
                item = sync_item_meta(g["queue"][g["playing_index"]]["ItemId"])
            elif s.get("item_id"):
                item = sync_item_meta(s["item_id"])
            state = g["state"] if g else "Idle"
            out.append({
                "Id": s["id"], "UserId": s["user_id"], "UserName": s["user_name"],
                "Client": "Splice", "DeviceName": "Splice " + s["device_id"], "DeviceId": s["device_id"],
                "ApplicationVersion": "dev", "IsActive": True,
                "LastActivityDate": sync_iso(now),
                "NowPlayingItem": item,
                "PlayState": {"IsPaused": state != "Playing", "PositionTicks": sync_current_ticks(g, now) if g else 0,
                              "PlaySessionId": None},
            })
        return out

class _WSConn:
    def __init__(self, wfile):
        self.wfile = wfile
        self.lock = threading.Lock()
        self.closed = False
    def send_text(self, data):
        with self.lock:
            if self.closed:
                return
            header = bytearray([0x81])
            n = len(data)
            if n < 126:
                header.append(n)
            elif n < 65536:
                header.append(126); header += struct.pack(">H", n)
            else:
                header.append(127); header += struct.pack(">Q", n)
            self.wfile.write(bytes(header) + data)
            self.wfile.flush()
    def send_pong(self, payload):
        with self.lock:
            if self.closed:
                return
            self.wfile.write(bytes([0x8A, len(payload)]) + payload)
            self.wfile.flush()
    def close(self):
        with self.lock:
            if not self.closed:
                try:
                    self.wfile.write(bytes([0x88, 0]))
                    self.wfile.flush()
                except Exception:
                    pass
                self.closed = True

def _ws_read_exact(rfile, n):
    out = b""
    while len(out) < n:
        chunk = rfile.read(n - len(out))
        if not chunk:
            return None
        out += chunk
    return out

def sync_ws_serve(handler):
    key = handler.headers.get("Sec-WebSocket-Key") or ""
    accept = base64.b64encode(hashlib.sha1((key + WS_GUID).encode()).digest()).decode()
    handler.send_response(101)
    handler.send_header("Upgrade", "websocket")
    handler.send_header("Connection", "Upgrade")
    handler.send_header("Sec-WebSocket-Accept", accept)
    handler.end_headers()
    handler.close_connection = True
    parsed = urlparse(handler.path)
    query = parse_qs(parsed.query)
    device, token, user_id, user_name = sync_auth(handler, query)
    s = sync_ensure_session(device, token, user_id, user_name)
    conn = _WSConn(handler.wfile)
    with SYNC_LOCK:
        SYNC["ws"].setdefault(s["id"], []).append(conn)
    sync_log("ws_open", session=s["id"], user=s["user_name"])
    try:
        while True:
            head = _ws_read_exact(handler.rfile, 2)
            if not head:
                break
            b1, b2 = head[0], head[1]
            opcode = b1 & 0x0F
            masked = bool(b2 & 0x80)
            length = b2 & 0x7F
            if length == 126:
                ext = _ws_read_exact(handler.rfile, 2)
                if not ext: break
                length = struct.unpack(">H", ext)[0]
            elif length == 127:
                ext = _ws_read_exact(handler.rfile, 8)
                if not ext: break
                length = struct.unpack(">Q", ext)[0]
            mask = _ws_read_exact(handler.rfile, 4) if masked else b"\x00\x00\x00\x00"
            payload = _ws_read_exact(handler.rfile, length) if length else b""
            if payload is None:
                break
            if masked:
                payload = bytes(payload[i] ^ mask[i % 4] for i in range(len(payload)))
            if opcode == 0x8:
                break
            if opcode == 0x9:
                conn.send_pong(payload)
    except Exception:
        pass
    finally:
        with SYNC_LOCK:
            lst = SYNC["ws"].get(s["id"], [])
            if conn in lst:
                lst.remove(conn)
        try:
            conn.close()
        except Exception:
            pass
        sync_log("ws_close", session=s["id"])

def sync_message(handler, session_id, body):
    header = str(body.get("Header") or "")
    text = str(body.get("Text") or "")
    msg = {"MessageType": "GeneralCommand", "MessageId": str(uuid.uuid4()),
           "Data": {"Name": "DisplayMessage", "Arguments": {
               "Header": header, "Text": text,
               "TimeoutMs": str(body.get("TimeoutMs") or 0)}}}
    sync_ws_send(session_id, msg)

def sync_handle_get(handler, path, query):
    if path == "/GetUtcTime":
        now = sync_now_ms()
        sync_log("get_utc_time")
        return handler.send_json({"RequestReceptionTime": sync_iso(now), "ResponseTransmissionTime": sync_iso(sync_now_ms())})
    if path == "/__watch/log":
        with SYNC_LOCK:
            data = {"events": list(SYNC["events"]), "requests": list(SYNC["requests"]),
                    "groups": [sync_group_info(g) for g in SYNC["groups"].values()]}
        return handler.send_json(data)
    if path == "/__watch/reset":
        with SYNC_LOCK:
            SYNC["events"].clear(); SYNC["requests"].clear()
            SYNC["groups"].clear(); SYNC["sessions"].clear()
        return handler.send_json({"ok": True})
    if path == "/SyncPlay/List":
        with SYNC_LOCK:
            groups = [sync_group_info(g) for g in SYNC["groups"].values() if g["participants"]]
        return handler.send_json(groups)
    m = re.match(r"^/SyncPlay/([0-9a-fA-F-]+)$", path)
    if m:
        with SYNC_LOCK:
            g = SYNC["groups"].get(m.group(1))
            if not g:
                return handler.send_json({}, 404)
            return handler.send_json(sync_group_info(g))
    return None

def sync_handle_post(handler, path, query, body):
    device, token, user_id, user_name = sync_auth(handler, query)
    with SYNC_LOCK:
        s = sync_ensure_session(device, token, user_id, user_name)
        SYNC["requests"].append({"t": sync_now_ms(), "method": "POST", "path": path, "session": s["id"]})
    if path == "/SyncPlay/New":
        return handler.send_json(sync_new_group(handler, query, s, body))
    elif path == "/SyncPlay/Join":
        sync_join_group(handler, query, s, body)
    elif path == "/SyncPlay/Leave":
        sync_leave_group(handler, query, s, body)
    elif path == "/SyncPlay/Pause":
        sync_pause(handler, query, s, body)
    elif path == "/SyncPlay/Unpause":
        sync_unpause(handler, query, s, body)
    elif path == "/SyncPlay/Stop":
        sync_stop(handler, query, s, body)
    elif path == "/SyncPlay/Seek":
        sync_seek(handler, query, s, body)
    elif path == "/SyncPlay/Buffering":
        sync_buffering(handler, query, s, body)
    elif path == "/SyncPlay/Ready":
        sync_ready(handler, query, s, body)
    elif path == "/SyncPlay/SetIgnoreWait":
        sync_set_ignore_wait(handler, query, s, body)
    elif path == "/SyncPlay/Ping":
        sync_ping(handler, query, s, body)
    elif path == "/SyncPlay/SetNewQueue":
        sync_set_new_queue(handler, query, s, body)
    elif path == "/SyncPlay/SetPlaylistItem":
        sync_set_playlist_item(handler, query, s, body)
    elif path == "/SyncPlay/SetRepeatMode" or path == "/SyncPlay/SetShuffleMode" or path == "/SyncPlay/Queue" or path == "/SyncPlay/RemoveFromPlaylist" or path == "/SyncPlay/MovePlaylistItem":
        pass
    else:
        return None
    return handler.send_empty(204)

MAX_BODY_BYTES = 100 * 1024 * 1024

class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, fmt, *args):
        pass

    def cors(self):
        self.send_header("Access-Control-Allow-Origin", "*")
        self.send_header("Access-Control-Allow-Headers", "authorization, content-type, range")
        self.send_header("Access-Control-Allow-Methods", "GET, HEAD, POST, DELETE, OPTIONS")

    def body(self):
        try:
            n = int(self.headers.get("Content-Length") or 0)
        except ValueError:
            n = -1
        if n < 0:
            self.close_connection = True
            self.send_json({"error": "invalid Content-Length"}, 400)
            return None
        if n > MAX_BODY_BYTES:
            self.close_connection = True
            self.send_json({"error": "request body too large"}, 413)
            return None
        return self.rfile.read(n) if n else b""

    def send_json(self, value, status=200):
        data = json.dumps(value).encode()
        self.send_response(status)
        self.cors()
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def send_empty(self, status=204):
        self.send_response(status)
        self.cors()
        self.send_header("Content-Length", "0")
        self.end_headers()

    def send_file(self, path, ctype, head=False):
        """A file, honouring a single HTTP range (AVPlayer starts with `bytes=0-1`)."""
        if not os.path.isfile(path):
            return self.send_json({}, 404)
        size = os.path.getsize(path)
        start, end = 0, size - 1
        m = re.match(r"bytes=(\d*)-(\d*)", self.headers.get("Range") or "")
        if m and (m.group(1) or m.group(2)):
            if m.group(1):
                start = int(m.group(1))
                if m.group(2):
                    end = min(int(m.group(2)), size - 1)
            else:
                start = max(0, size - int(m.group(2)))
            self.send_response(206)
            self.send_header("Content-Range", f"bytes {start}-{end}/{size}")
        else:
            self.send_response(200)
        self.cors()
        self.send_header("Content-Type", ctype)
        self.send_header("Accept-Ranges", "bytes")
        self.send_header("Content-Length", str(end - start + 1))
        self.end_headers()
        if head:
            return
        with open(path, "rb") as f:
            f.seek(start)
            left = end - start + 1
            try:
                while left > 0:
                    chunk = f.read(min(left, 256 * 1024))
                    if not chunk:
                        break
                    self.wfile.write(chunk)
                    left -= len(chunk)
            except (BrokenPipeError, ConnectionResetError):
                pass

    def media(self, path, head=False):
        """The clip (`/Videos/{id}/stream[.ext]`) and its HLS copy (`/videos/{id}/master.m3u8`,
        the playlists, segments and subtitles beside it). False when `path` isn't one."""
        if not MEDIA:
            return False
        m = re.match(r"^/videos/([^/]+)/stream(\.\w+)?$", path, re.I)
        if m:
            print(f"stream {path} range={self.headers.get('Range')}", flush=True)
            if m.group(1) in BROKEN_ITEMS:
                self.send_json({}, 404)
                return True
            if m.group(1) == "m13" and os.path.exists(os.path.join(MEDIA, "m13.mkv")):
                self.send_file(os.path.join(MEDIA, "m13.mkv"), "video/x-matroska", head)
            elif m.group(1) in MULTI_ITEMS and os.path.exists(os.path.join(MEDIA, multi_file(m.group(1)))):
                self.send_file(os.path.join(MEDIA, multi_file(m.group(1))), "video/x-matroska", head)
            else:
                self.send_file(os.path.join(MEDIA, "clip.mp4"), "video/mp4", head)
            return True
        m = re.match(r"^/videos/([^/]+)/([^/]+)/subtitles/(\d+)(?:/\d+)?/stream\.([\w.-]+)$", path, re.I)
        if m:
            item_id, idx, fmt = m.group(1), int(m.group(3)), m.group(4).lower()
            query = urlparse(self.path).query.lower()
            auth = "api_key=" in query or "apikey=" in query
            print(f"subtitle {item_id} index={idx} format={fmt} auth={auth}", flush=True)
            rel = None
            streams = item_streams(item_id, include_private=True)
            target = next((s for s in streams if s.get("Type") == "Subtitle" and s.get("Index") == idx), None)
            if target is not None:
                rel = target.get("_file")
                if target.get("IsExternal") and fmt in ("vtt", "webvtt") and rel not in (None,):
                    # Text sidecars can be requested as WebVTT too; serve a VTT file if one exists.
                    if os.path.exists(os.path.join(MEDIA or "", "hls/subs.vtt")):
                        rel = "hls/subs.vtt"
            if rel is None:
                if item_id == "m13":
                    if idx == 0:
                        rel = "hls/subs.vtt" if fmt in ("vtt", "webvtt") else "external.srt"
                    elif idx == 3:
                        rel = "m13.ass" if fmt in ("ass", "ssa") else ("hls/subs.vtt" if fmt in ("vtt", "webvtt") else "clip.srt")
                    elif idx == 4:
                        rel = "m13.sup"
                elif idx == 2:
                    rel = ("hls/subs.vtt" if fmt in ("vtt", "webvtt") else
                           "m13.ass" if fmt in ("ass", "ssa") else "clip.srt")
            if rel:
                ctype = {"srt": "application/x-subrip", "subrip": "application/x-subrip",
                         "ass": "text/x-ssa", "ssa": "text/x-ssa", "sup": "application/octet-stream",
                         "pgssub": "application/octet-stream", "vtt": "text/vtt"}.get(fmt, "application/octet-stream")
                self.send_file(os.path.join(MEDIA, rel), ctype, head)
                return True
            return False
        m = re.match(r"^/videos/([^/]+)/([\w.-]+)$", path, re.I)
        ctypes = {"m3u8": "application/vnd.apple.mpegurl", "ts": "video/mp2t", "vtt": "text/vtt"}
        if m and m.group(2).rsplit(".", 1)[-1] in ctypes:
            name = m.group(2)
            if name.endswith(".m3u8"):
                print(f"hls {m.group(1)} {name}", flush=True)
            self.send_file(os.path.join(MEDIA, "hls", name), ctypes[name.rsplit(".", 1)[-1]], head)
            return True
        return False

    def do_OPTIONS(self):
        self.send_empty()

    def do_HEAD(self):
        if not self.media(urlparse(self.path).path, head=True):
            self.send_empty(404)

    def do_DELETE(self):
        if self.body() is None:
            return
        parsed = urlparse(self.path)
        if parsed.path.lower() == "/videos/activeencodings":
            print(f"stop encoding {parsed.query}", flush=True)
        m = re.match(r"^/UserPlayedItems/([^/]+)$", parsed.path)
        if m:
            with LOCK:
                if find(m.group(1)):
                    USERDATA[m.group(1)] = (0, False)
            return self.send_json({})
        m = re.match(r"^/UserFavoriteItems/([^/]+)$", parsed.path)
        if m:
            FAVORITES.discard(m.group(1))
            return self.send_json({})
        path = parsed.path
        query = parse_qs(parsed.query)
        m = re.match(r"^/Items/([^/]+)$", path)
        if m:
            iid = m.group(1)
            COLLECTIONS[:] = [c for c in COLLECTIONS if c["item"]["Id"] != iid]
            PLAYLISTS[:] = [pl for pl in PLAYLISTS if pl["item"]["Id"] != iid]
            return self.send_empty()
        m = re.match(r"^/Collections/([^/]+)/Items$", path)
        if m:
            c = collection_by_id(m.group(1))
            ids = split_comma((query.get("ids") or [""])[0])
            if c is not None:
                c["item_ids"] = [x for x in c["item_ids"] if x not in ids]
                return self.send_empty()
            return self.send_json({}, 404)
        m = re.match(r"^/Collections/([^/]+)$", path)
        if m:
            cid = m.group(1)
            COLLECTIONS[:] = [c for c in COLLECTIONS if c["item"]["Id"] != cid]
            return self.send_empty()
        m = re.match(r"^/Playlists/([^/]+)/Items$", path)
        if m:
            p = playlist_by_id(m.group(1))
            ids = split_comma((query.get("entryIds") or [""])[0])
            if p is not None:
                p["entries"] = [e for e in p["entries"] if e["EntryId"] not in ids]
                return self.send_empty()
            return self.send_json({}, 404)
        m = re.match(r"^/Playlists/([^/]+)$", path)
        if m:
            pid = m.group(1)
            PLAYLISTS[:] = [p for p in PLAYLISTS if p["item"]["Id"] != pid]
            return self.send_empty()
        with LOCK:
            if path == "/System/Logs/Log":
                pass
            elif path == "/Branding/Splashscreen":
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                ADMIN["branding"]["SplashscreenEnabled"] = False
                return self.send_empty()
            elif path == "/Users" or path.startswith("/Users/"):
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                m2 = re.match(r"^/Users/([^/]+)$", path)
                if m2:
                    ADMIN["users"] = [u for u in ADMIN["users"] if u["Id"] != m2.group(1)]
                return self.send_empty()
            elif path == "/Devices":
                did = (query.get("id") or [""])[0]
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                ADMIN["devices"]["Items"] = [d for d in ADMIN["devices"]["Items"] if d["Id"] != did]
                ADMIN["devices"]["TotalRecordCount"] = len(ADMIN["devices"]["Items"])
                return self.send_empty()
            elif path == "/Plugins" or path.startswith("/Plugins/"):
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                parts = path.strip("/").split("/")
                if len(parts) >= 2:
                    ADMIN["plugins"] = [p for p in ADMIN["plugins"] if p["Id"] != parts[1]]
                return self.send_empty()
            elif path.startswith("/Auth/Keys/"):
                key = path.rsplit("/", 1)[-1]
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                ADMIN["keys"]["Items"] = [k for k in ADMIN["keys"]["Items"] if k["AccessToken"] != key]
                ADMIN["keys"]["TotalRecordCount"] = len(ADMIN["keys"]["Items"])
                return self.send_empty()
            elif path == "/Library/VirtualFolders":
                name = (query.get("name") or [""])[0]
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                ADMIN["folders"] = [f for f in ADMIN["folders"] if f["Name"] != name]
                return self.send_empty()
            elif path.startswith("/ScheduledTasks/Running/"):
                tid = path.rsplit("/", 1)[-1]
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                for t in ADMIN["tasks"]:
                    if t["Id"] == tid: t["State"] = "Idle"
                return self.send_empty()
            elif path == "/LiveTv/TunerHosts":
                tid = (query.get("id") or [""])[0]
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                ADMIN["livetv"]["TunerHosts"] = [t for t in ADMIN["livetv"]["TunerHosts"] if t["Id"] != tid]
                return self.send_empty()
            elif path == "/LiveTv/ListingProviders":
                pid = (query.get("id") or [""])[0]
                ADMIN_LOG.append({"method": "DELETE", "path": path, "query": parsed.query, "body": None})
                ADMIN["livetv"]["ListingProviders"] = [p for p in ADMIN["livetv"]["ListingProviders"] if p["Id"] != pid]
                return self.send_empty()
        self.send_json({})

    def do_POST(self):
        parsed_post = urlparse(self.path)
        path = parsed_post.path
        post_query = parse_qs(parsed_post.query)
        raw = self.body()
        if raw is None:
            return
        try:
            body = json.loads(raw) if raw else {}
        except ValueError:
            body = {}
        if path.startswith("/SyncPlay/"):
            return sync_handle_post(self, path, post_query, body if isinstance(body, dict) else {})
        m = re.match(r"^/Sessions/([^/]+)/Message$", path)
        if m:
            sync_message(self, m.group(1), body if isinstance(body, dict) else {})
        if path.endswith("/AuthenticateByName"):
            uname = (body.get("Username") if isinstance(body, dict) else None) or "leo"
            if str(uname).lower() == "sam":
                return self.send_json({"AccessToken": "sam-token", "ServerId": "dev-server",
                                       "User": {"Id": "u2", "Name": "sam", "PrimaryImageTag": None}})
            return self.send_json({"AccessToken": "dev-token", "ServerId": "dev-server",
                                   "User": {"Id": "u1", "Name": "leo", "PrimaryImageTag": None}})
        m = re.match(r"^/Items/([^/]+)$", path)
        if m:
            c = collection_by_id(m.group(1))
            if c is not None and isinstance(body, dict):
                if body.get("Name"): c["item"]["Name"] = str(body["Name"])
                if body.get("Overview") is not None: c["item"]["Overview"] = str(body["Overview"])
            return self.send_empty()
        if path.startswith("/Collections") or path.startswith("/Playlists"):
            query = parse_qs(urlparse(self.path).query)
            ids_q = split_comma((query.get("ids") or [""])[0])
            m = re.match(r"^/Collections/([^/]+)/Items$", path)
            if m:
                c = collection_by_id(m.group(1))
                if c is None: return self.send_json({}, 404)
                for iid in ids_q:
                    if media_by_id(iid) is not None and iid not in c["item_ids"]:
                        c["item_ids"].append(iid)
                return self.send_empty()
            if path == "/Collections":
                name = (query.get("name") or [(body.get("Name") if isinstance(body, dict) else "") or "Untitled"])[0]
                cid = f"col{COLLECTIONS and (max([int(c['item']['Id'][3:]) for c in COLLECTIONS if c['item']['Id'][3:].isdigit()] or [0]) + 1) or NEXT_COLLECTION[0]}"
                NEXT_COLLECTION[0] = max(NEXT_COLLECTION[0], int(cid[3:]) + 1)
                c = boxset(cid, str(name), "", [])
                COLLECTIONS.append(c)
                return self.send_json(collection_out(c))
            m = re.match(r"^/Collections/([^/]+)$", path)
            if m:
                c = collection_by_id(m.group(1))
                if c is None: return self.send_json({}, 404)
                name = (query.get("name") or [(body.get("Name") if isinstance(body, dict) else "") or ""])[0]
                if name: c["item"]["Name"] = str(name)
                return self.send_empty()
            m = re.match(r"^/Items/([^/]+)$", path)
            if m:
                c = collection_by_id(m.group(1))
                if c is not None and isinstance(body, dict):
                    if body.get("Name"): c["item"]["Name"] = str(body["Name"])
                    if body.get("Overview") is not None: c["item"]["Overview"] = str(body["Overview"])
                return self.send_empty()
            m = re.match(r"^/Playlists$", path)
            if m:
                name = (body.get("Name") if isinstance(body, dict) else None) or "New Playlist"
                ids = (body.get("Ids") if isinstance(body, dict) else None) or ids_q
                media_type = (body.get("MediaType") if isinstance(body, dict) else None) or "Video"
                plid = f"pl{NEXT_PLAYLIST[0]}"
                NEXT_PLAYLIST[0] += 1
                valid = [iid for iid in ids if media_by_id(iid) is not None]
                p = playlist_fixture(plid, str(name), str(media_type), "", valid)
                p["item"]["Id"] = plid
                p["item"]["ImageTags"] = {"Primary": f"{plid}-tag"}
                p["item"]["ImageBlurHashes"]["Primary"] = {f"{plid}-tag": blurhash_for(f"{plid}-tag")}
                p["item"]["BackdropImageTags"] = [f"{plid}-back"]
                p["item"]["ImageBlurHashes"]["Backdrop"] = {f"{plid}-back": blurhash_for(f"{plid}-back")}
                for i, e in enumerate(p["entries"]):
                    e["EntryId"] = f"pe-{plid}-{i}"
                PLAYLISTS.append(p)
                return self.send_json(playlist_out(p))
            m = re.match(r"^/Playlists/([^/]+)/Items$", path)
            if m:
                p = playlist_by_id(m.group(1))
                if p is None: return self.send_json({}, 404)
                for iid in ids_q:
                    if media_by_id(iid) is None: continue
                    NEXT_ENTRY[0] += 1
                    p["entries"].append({"EntryId": f"pe-{NEXT_ENTRY[0]}", "ItemId": iid})
                return self.send_empty()
            m = re.match(r"^/Playlists/([^/]+)/Items/([^/]+)/Move/(\d+)$", path)
            if m:
                p = playlist_by_id(m.group(1))
                if p is None: return self.send_json({}, 404)
                idx = next((i for i, e in enumerate(p["entries"]) if e["EntryId"] == m.group(2)), None)
                if idx is not None:
                    e = p["entries"].pop(idx)
                    at = max(0, min(int(m.group(3)), len(p["entries"])))
                    p["entries"].insert(at, e)
                return self.send_empty()
            m = re.match(r"^/Playlists/([^/]+)$", path)
            if m:
                p = playlist_by_id(m.group(1))
                if p is None: return self.send_json({}, 404)
                if isinstance(body, dict):
                    if body.get("Name"): p["item"]["Name"] = str(body["Name"])
                    if isinstance(body.get("Ids"), list):
                        order = [str(x) for x in body["Ids"]]
                        by_entry = {e["EntryId"]: e for e in p["entries"]}
                        if all(x in by_entry for x in order) and len(order) == len(p["entries"]):
                            p["entries"] = [by_entry[x] for x in order]
                return self.send_empty()
        m = re.match(r"^/Items/([^/]+)/PlaybackInfo$", path)
        if m:
            return self.send_json(playback_info(m.group(1), body))
        m = re.match(r"^/Items/([^/]+)/RemoteSearch/Subtitles/([^/]+)$", path)
        if m:
            item_id, subtitle_id = m.group(1), unquote(m.group(2))
            schedule_downloaded_subtitle(item_id, subtitle_id)
            return self.send_empty(204)
        if path in ("/Sessions/Playing", "/Sessions/Playing/Progress", "/Sessions/Playing/Stopped"):
            reported(path, body)
            return self.send_empty()
        m = re.match(r"^/UserPlayedItems/([^/]+)$", path)
        if m:
            with LOCK:
                if find(m.group(1)):
                    USERDATA[m.group(1)] = (0, True)
            return self.send_json({})
        m = re.match(r"^/UserFavoriteItems/([^/]+)$", path)
        if m:
            FAVORITES.add(m.group(1))
            return self.send_json({})
        # ── admin fixture writes ──
        parsed = urlparse(self.path)
        pquery = parse_qs(parsed.query)
        def log_write():
            ADMIN_LOG.append({"method": "POST", "path": path, "query": parsed.query, "body": body})
        with LOCK:
            if path == "/System/Configuration":
                log_write(); ADMIN["config"].update(body); return self.send_empty()
            if path in ("/System/Configuration/Branding", "/System/Configuration/branding"):
                log_write(); ADMIN["branding"].update(body); return self.send_empty()
            if path.startswith("/System/Configuration/"):
                key = path.rsplit("/", 1)[-1]
                log_write()
                if key == "encoding": ADMIN["encoding"].update(body)
                elif key == "network": ADMIN["network"].update(body)
                elif key == "metadata": ADMIN["metadata"].update(body)
                elif key == "xbmcmetadata": ADMIN["xbmc"].update(body)
                elif key == "livetv": ADMIN["livetv"].update(body)
                return self.send_empty()
            if path == "/System/Restart":
                log_write(); ADMIN["restarts"].append("restart"); ADMIN["info"]["HasPendingRestart"] = False; return self.send_empty()
            if path == "/System/Shutdown":
                log_write(); ADMIN["restarts"].append("shutdown"); return self.send_empty()
            if path == "/Library/Refresh":
                log_write(); return self.send_empty()
            m = re.match(r"^/Items/([^/]+)/Refresh$", path)
            if m:
                log_write(); return self.send_empty()
            if path == "/Library/VirtualFolders/LibraryOptions":
                log_write()
                fid = body.get("Id")
                for f in ADMIN["folders"]:
                    if f["ItemId"] == fid or f["Name"] == fid:
                        f["LibraryOptions"] = body.get("LibraryOptions", f["LibraryOptions"])
                return self.send_empty()
            if path == "/Library/VirtualFolders/Name":
                log_write()
                name = (pquery.get("name") or [""])[0]; new = (pquery.get("newName") or [""])[0]
                for f in ADMIN["folders"]:
                    if f["Name"] == name: f["Name"] = new
                return self.send_empty()
            if path == "/Users/New":
                log_write()
                nid = "u" + str(len(ADMIN["users"]) + 1)
                u = _user(nid, body.get("Name", "new"))
                if body.get("Password"): u["HasPassword"] = True
                ADMIN["users"].append(u)
                return self.send_json(u)
            if path == "/Users":
                log_write()
                uid = (pquery.get("userId") or [""])[0]
                for i, u in enumerate(ADMIN["users"]):
                    if u["Id"] == uid:
                        merged = dict(u); merged.update(body); merged["Id"] = uid
                        ADMIN["users"][i] = merged
                        return self.send_json(merged)
                return self.send_json({}, 404)
            m = re.match(r"^/Users/([^/]+)/Policy$", path)
            if m:
                log_write()
                uid = m.group(1)
                for u in ADMIN["users"]:
                    if u["Id"] == uid: u["Policy"] = body
                return self.send_empty()
            if path == "/Users/Password":
                log_write()
                uid = (pquery.get("userId") or [""])[0]
                ADMIN["password_resets"].append({"userId": uid, "body": body})
                return self.send_empty()
            if path == "/Users/Configuration":
                log_write()
                uid = (pquery.get("userId") or [""])[0]
                for u in ADMIN["users"]:
                    if u["Id"] == uid: u["Configuration"] = body
                return self.send_empty()
            if path == "/Devices/Options":
                log_write()
                did = (pquery.get("id") or [""])[0]
                for d in ADMIN["devices"]["Items"]:
                    if d["Id"] == did: d["CustomName"] = body.get("CustomName", "")
                return self.send_empty()
            m = re.match(r"^/Plugins/([^/]+)/([^/]+)/(Enable|Disable)$", path)
            if m:
                log_write()
                pid = m.group(1)
                for p in ADMIN["plugins"]:
                    if p["Id"] == pid: p["Status"] = "Active" if m.group(3) == "Enable" else "Disabled"
                return self.send_empty()
            m = re.match(r"^/Packages/Installed/(.+)$", path)
            if m:
                log_write()
                guid = (pquery.get("assemblyGuid") or [""])[0]
                ver = (pquery.get("version") or ["0"])[0]
                pkg = next((p for p in ADMIN["packages"] if p["guid"] == guid), None)
                name = pkg["name"] if pkg else m.group(1)
                existing = next((p for p in ADMIN["plugins"] if p["Id"] == guid), None)
                if existing: existing["Version"] = ver
                elif pkg:
                    ADMIN["plugins"].append({"Name": name, "Version": ver, "Id": guid,
                        "Description": pkg.get("description", ""), "CanUninstall": True,
                        "HasImage": False, "Status": "Active"})
                return self.send_empty()
            if path == "/Repositories":
                log_write(); ADMIN["repos"] = body; return self.send_empty()
            if path == "/Auth/Keys":
                log_write()
                app = (pquery.get("app") or [""])[0]
                token = "key-" + str(len(ADMIN["keys"]["Items"]) + 1)
                ADMIN["keys"]["Items"].append({"Id": 0, "AccessToken": token, "DeviceId": "",
                    "AppName": app, "AppVersion": "", "DeviceName": "", "UserId": "00000000000000000000000000000000",
                    "IsActive": True, "DateCreated": _iso(0), "DateLastActivity": _iso(0)})
                ADMIN["keys"]["TotalRecordCount"] = len(ADMIN["keys"]["Items"])
                return self.send_empty()
            if path == "/Backup/Create":
                log_write()
                name = "backup-" + _iso(0).replace(":", "-") + ".zip"
                manifest = {"ServerVersion": ADMIN["info"]["Version"], "BackupEngineVersion": "1.0",
                            "DateCreated": _iso(0), "Path": name,
                            "Options": body if isinstance(body, dict) else {}}
                ADMIN["backups"].append(manifest)
                return self.send_json(manifest)
            if path == "/Backup/Restore":
                log_write(); ADMIN["restarts"].append("restore:" + str(body.get("ArchiveFileName"))); return self.send_empty()
            m = re.match(r"^/Sessions/([^/]+)/Playing/Stop$", path)
            if m:
                log_write()
                ADMIN["sessions"] = [s for s in ADMIN["sessions"] if s["Id"] != m.group(1)]
                return self.send_empty()
            m = re.match(r"^/Sessions/([^/]+)/Message$", path)
            if m:
                log_write(); return self.send_empty()
            m = re.match(r"^/ScheduledTasks/Running/([^/]+)$", path)
            if m:
                log_write()
                for t in ADMIN["tasks"]:
                    if t["Id"] == m.group(1): t["State"] = "Running"; t["CurrentProgressPercentage"] = 0
                return self.send_empty()
            m = re.match(r"^/ScheduledTasks/([^/]+)/Triggers$", path)
            if m:
                log_write()
                for t in ADMIN["tasks"]:
                    if t["Id"] == m.group(1): t["Triggers"] = body
                return self.send_empty()
            if path == "/LiveTv/TunerHosts":
                log_write()
                item = dict(body); item["Id"] = "tuner-" + str(len(ADMIN["livetv"]["TunerHosts"]) + 1)
                ADMIN["livetv"]["TunerHosts"].append(item)
                return self.send_json(item)
            if path == "/LiveTv/ListingProviders":
                log_write()
                item = dict(body); item["Id"] = "prov-" + str(len(ADMIN["livetv"]["ListingProviders"]) + 1)
                ADMIN["livetv"]["ListingProviders"].append(item)
                return self.send_json(item)
        return self.send_json({})

    def send_segments(self, item_id):
        """Jellyfin 10.10+ MediaSegments for one item; Andor 404s so the plugin fallback runs."""
        if item_id.startswith("s3-"):
            return self.send_json({}, 404)
        items = [{
            "Id": f"{item_id}-seg-{n}", "ItemId": item_id, "Type": kind,
            "StartTicks": int(start * 10_000_000), "EndTicks": int(end * 10_000_000),
        } for n, (kind, start, end) in enumerate(SEGMENTS.get(item_id, []))]
        print(f"MediaSegments {item_id}: {[i['Type'] for i in items]}", flush=True)
        return self.send_json({"Items": items, "TotalRecordCount": len(items)})

    def do_GET(self):
        parsed = urlparse(self.path)
        path, query = parsed.path, parse_qs(parsed.query)
        if path == "/socket" and (self.headers.get("Upgrade") or "").lower() == "websocket":
            return sync_ws_serve(self)
        if path == "/GetUtcTime" or path.startswith("/SyncPlay/") or path.startswith("/__watch/"):
            handled = sync_handle_get(self, path, query)
            if handled is not None or path == "/GetUtcTime":
                return
        if ADMIN_DELAY > 0 and path.startswith(("/System", "/Items/Counts", "/Users", "/Library", "/Plugins", "/Packages", "/Repositories", "/Devices", "/Auth", "/Backup", "/Environment", "/ScheduledTasks", "/Localization", "/Branding", "/Channels", "/LiveTv")):
            time.sleep(ADMIN_DELAY)
        if re.match(r"^/videos/", path, re.I) and self.media(path):
            return
        if path.startswith("/__admin/"):
            with LOCK:
                if path == "/__admin/log":
                    return self.send_json({"log": ADMIN_LOG})
                return self.send_json({"state": ADMIN, "log": ADMIN_LOG})
        if path == "/System/Info":
            with LOCK: return self.send_json(ADMIN["info"])
        if path == "/System/Configuration":
            with LOCK: return self.send_json(ADMIN["config"])
        if path == "/System/Configuration/Branding":
            with LOCK: return self.send_json(ADMIN["branding"])
        if path == "/Branding/Configuration":
            with LOCK: return self.send_json(dict(ADMIN["branding"]))
        if path == "/Branding/Css":
            self.send_response(200); self.cors(); self.send_header("Content-Type", "text/css")
            data = (ADMIN["branding"].get("CustomCss") or "").encode()
            self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data); return
        if path == "/System/Configuration/encoding":
            with LOCK: return self.send_json(ADMIN["encoding"])
        if path == "/System/Configuration/network":
            with LOCK: return self.send_json(ADMIN["network"])
        if path == "/System/Configuration/metadata":
            with LOCK: return self.send_json(ADMIN["metadata"])
        if path == "/System/Configuration/xbmcmetadata":
            with LOCK: return self.send_json(ADMIN["xbmc"])
        if path == "/System/Configuration/livetv":
            with LOCK: return self.send_json(ADMIN["livetv"])
        if path == "/Items/Counts":
            with LOCK: return self.send_json(ADMIN["counts"])
        if path == "/Sessions":
            with SYNC_LOCK:
                dynamic = sync_sessions_list() if SYNC["sessions"] else []
            if dynamic:
                return self.send_json(dynamic)
            with LOCK: return self.send_json(ADMIN["sessions"])
        if path == "/ScheduledTasks":
            with LOCK: return self.send_json(ADMIN["tasks"])
        m = re.match(r"^/ScheduledTasks/([^/]+)$", path)
        if m:
            with LOCK:
                t = next((x for x in ADMIN["tasks"] if x["Id"] == m.group(1)), None)
                if t: return self.send_json(t)
            return self.send_json({}, 404)
        if path == "/System/ActivityLog/Entries":
            with LOCK:
                start = int((query.get("startIndex") or ["0"])[0])
                limit = int((query.get("limit") or ["50"])[0])
                items = ADMIN["activity"]["Items"][start:start + limit]
                if "hasUserId" not in {k.lower() for k in query}: pass
                return self.send_json({"Items": items, "TotalRecordCount": ADMIN["activity_total"], "StartIndex": start})
        if path == "/Environment/Drives":
            with LOCK: return self.send_json(ADMIN["drives"])
        if path == "/System/Info/Storage":
            with LOCK: return self.send_json(ADMIN["storage"])
        if path == "/Library/VirtualFolders":
            with LOCK: return self.send_json(ADMIN["folders"])
        if path == "/Library/MediaFolders":
            with LOCK:
                items = [{"Id": f["ItemId"], "Name": f["Name"], "CollectionType": f["CollectionType"]} for f in ADMIN["folders"]]
                return self.send_json({"Items": items, "TotalRecordCount": len(items)})
        if path == "/Users/Me":
            auth = self.headers.get("Authorization") or ""
            with LOCK:
                if "sam-token" in auth:
                    u = next((x for x in ADMIN["users"] if x["Id"] == "u2"), ADMIN["users"][0])
                else:
                    u = next((x for x in ADMIN["users"] if x["Id"] == "u1"), ADMIN["users"][0])
                return self.send_json(u)
        if path == "/Users":
            with LOCK: return self.send_json(ADMIN["users"])
        m = re.match(r"^/Users/([^/]+)$", path)
        if m:
            with LOCK:
                u = next((x for x in ADMIN["users"] if x["Id"] == m.group(1)), None)
                if u: return self.send_json(u)
            return self.send_json({}, 404)
        if path == "/Devices":
            with LOCK: return self.send_json(ADMIN["devices"])
        if path == "/Devices/Options":
            did = (query.get("id") or [""])[0]
            with LOCK:
                d = next((x for x in ADMIN["devices"]["Items"] if x["Id"] == did), None)
                return self.send_json({"Id": 0, "DeviceId": did, "CustomName": (d or {}).get("CustomName", "")})
        if path == "/Plugins":
            with LOCK: return self.send_json(ADMIN["plugins"])
        if path == "/Packages":
            with LOCK: return self.send_json(ADMIN["packages"])
        if path == "/Repositories":
            with LOCK: return self.send_json(ADMIN["repos"])
        if path == "/Auth/Keys":
            with LOCK: return self.send_json(ADMIN["keys"])
        if path == "/Auth/Providers":
            with LOCK: return self.send_json(ADMIN["providers"])
        if path == "/Auth/PasswordResetProviders":
            with LOCK: return self.send_json(ADMIN["reset_providers"])
        if path == "/Backup":
            with LOCK: return self.send_json(ADMIN["backups"])
        if path == "/System/Logs":
            with LOCK: return self.send_json(ADMIN["logs"])
        if path == "/System/Logs/Log":
            name = (query.get("name") or [""])[0]
            if not any(l["Name"] == name for l in ADMIN["logs"]): return self.send_json({}, 404)
            lines = [f"{_iso(0, (600 - i) * 5)} [INF] [{i+1}] Sample Jellyfin log line for {name} — request handled in {i % 50}ms" for i in range(480)]
            data = ("\n".join(lines) + "\n").encode()
            self.send_response(200); self.cors(); self.send_header("Content-Type", "text/plain; charset=utf-8")
            self.send_header("Content-Length", str(len(data))); self.end_headers(); self.wfile.write(data); return
        if path == "/Localization/Options":
            with LOCK: return self.send_json(ADMIN["loc"])
        if path == "/Localization/Countries":
            with LOCK: return self.send_json(ADMIN["countries"])
        if path == "/Localization/ParentalRatings":
            with LOCK: return self.send_json(ADMIN["ratings"])
        if path == "/Channels":
            with LOCK: return self.send_json(ADMIN["channels"])
        if path == "/LiveTv/Info":
            with LOCK:
                return self.send_json({"IsEnabled": True, "EnabledUsers": [], "Services": [
                    {"Name": "Emby", "Status": "Ok", "Version": "1.0", "HasUpdateAvailable": False,
                     "IsVisible": True, "Tuners": [{"Id": "tuner-1", "Name": "Living Room HDHomeRun",
                                                    "Version": "1.0", "Status": "Ok"}]}]})
        if path == "/LiveTv/TunerHosts/Types":
            with LOCK: return self.send_json(ADMIN["tuner_types"])
        if path == "/LiveTv/ListingProviders/Default":
            with LOCK: return self.send_json(ADMIN["listing_default"])
        if path == "/System/Info/Public":
            return self.send_json({"ServerName": "Splice Dev Server", "Version": "10.11.0", "Id": "dev-server"})
        if path == "/Users/Me":
            auth = self.headers.get("Authorization") or ""
            with LOCK:
                if "sam-token" in auth:
                    u = next((x for x in ADMIN["users"] if x["Id"] == "u2"), ADMIN["users"][0])
                else:
                    u = next((x for x in ADMIN["users"] if x["Id"] == "u1"), ADMIN["users"][0])
                return self.send_json(u)
        if path == "/UserItems/Resume":
            resume, _, _ = home()
            return self.send_json({"Items": resume, "TotalRecordCount": len(resume)})
        if path == "/Shows/NextUp":
            # Jellyfin binds query names case-insensitively; so does this.
            flag = next((v[0] for k, v in query.items() if k.lower() == "enableresumable"), "true")
            _, next_up, _ = home(flag.lower() != "false")
            return self.send_json({"Items": next_up, "TotalRecordCount": len(next_up)})
        if path == "/Items/Latest":
            return self.send_json(uds(MOVIES[:6] + SERIES[:2]))
        if path == "/UserViews":
            return self.send_json({"Items": [
                {"Id": "lib-movies", "Name": "Movies", "CollectionType": "movies"},
                {"Id": "lib-shows", "Name": "Shows", "CollectionType": "tvshows"},
            ]})
        if path == "/Collections":
            out = [ud(collection_out(c)) for c in list(COLLECTIONS)]
            return self.send_json({"Items": out, "TotalRecordCount": len(out)})
        if path == "/Playlists":
            out = [ud(playlist_out(p)) for p in list(PLAYLISTS)]
            return self.send_json({"Items": out, "TotalRecordCount": len(out)})
        m = re.match(r"^/Playlists/([^/]+)/Items$", path)
        if m:
            p = playlist_by_id(m.group(1))
            if p is None: return self.send_json({}, 404)
            out = []
            for e in p["entries"]:
                media = media_by_id(e["ItemId"])
                if media is None: continue
                dto = ud(media)
                dto["PlaylistItemId"] = e["EntryId"]
                out.append(dto)
            return self.send_json({"Items": out, "TotalRecordCount": len(out)})
        if path in ("/Items/Filters", "/Items/Filters2"):
            parent = qarg(query, "parentid")
            types = (qarg(query, "includeitemtypes") or "").lower()
            if parent == "lib-movies" or (not parent and "movie" in types):
                pool = MOVIES
            elif parent == "lib-shows" or (not parent and "series" in types):
                pool = SERIES
            else:
                pool = MOVIES + SERIES
            genres = sorted({g for x in pool for g in x.get("Genres", [])}, key=str.lower)
            ratings = sorted({x["OfficialRating"] for x in pool if x.get("OfficialRating")}, key=str.lower)
            years = sorted({x["ProductionYear"] for x in pool if x.get("ProductionYear")})
            if path == "/Items/Filters2":
                return self.send_json({"Genres": [{"Name": g, "Id": f"genre-{i}"} for i, g in enumerate(genres)], "Tags": []})
            return self.send_json({"Genres": genres, "OfficialRatings": ratings, "Years": years, "Tags": []})
        if path == "/Items":
            filters = (qarg(query, "filters") or "").lower()
            if "isfavorite" in filters:
                favs = [x for x in MOVIES + SERIES if x["Id"] in FAVORITES]
                return self.send_json({"Items": uds(favs), "TotalRecordCount": len(favs)})
            parent = qarg(query, "parentid")
            c = collection_by_id(parent) if parent else None
            if c is not None:
                with LOCK:
                    pool = [media_by_id(i) for i in c["item_ids"]]
                pool = [x for x in pool if x is not None and x.get("Type") != "Episode"]
                page_items, total = query_items(pool, query)
                return self.send_json({"Items": uds(page_items), "TotalRecordCount": total})
            if parent == "lib-movies":
                page_items, total = query_items(MOVIES, query)
                return self.send_json({"Items": uds(page_items), "TotalRecordCount": total})
            if parent == "lib-shows":
                page_items, total = query_items(SERIES, query)
                return self.send_json({"Items": uds(page_items), "TotalRecordCount": total})
            term = (query.get("searchTerm") or [""])[0].lower()
            types = (qarg(query, "includeitemtypes") or "").lower()
            if not term and (qarg(query, "personids") or qarg(query, "genres") or qarg(query, "studios") or types in ("movie", "series", "episode")):
                if types == "movie":
                    pool = MOVIES
                elif types == "series":
                    pool = SERIES
                elif types == "episode":
                    pool = [e for eps in ALL_EPISODES.values() for e in eps]
                else:
                    pool = MOVIES + SERIES
                page_items, total = query_items(pool, query)
                return self.send_json({"Items": uds(page_items), "TotalRecordCount": total})
            hits = [x for x in MOVIES + SERIES if term in x["Name"].lower()]
            if not term:
                hits = MOVIES + SERIES
            try:
                limit = int((query.get("Limit") or ["0"])[0])
            except ValueError:
                limit = 0
            if limit > 0:
                hits = hits[:limit]
            return self.send_json({"Items": uds(hits), "TotalRecordCount": len(hits)})
        m = re.match(r"^/MediaSegments/([^/]+)$", path)
        if m:
            return self.send_segments(m.group(1))
        m = re.match(r"^/Items/([^/]+)/MediaSegments$", path)
        if m:
            return self.send_segments(m.group(1))
        if path == "/IntroSkipper/Segments":
            iid = (query.get("itemId") or [None])[0]
            if iid in PLUGIN_SEGMENTS:
                return self.send_json(PLUGIN_SEGMENTS[iid])
            return self.send_json({}, 404)
        m = re.match(r"^/Episode/([^/]+)/IntroTimestamps$", path)
        if m:
            iid = m.group(1)
            if iid in LEGACY_INTRO:
                return self.send_json({"EpisodeId": iid, **LEGACY_INTRO[iid]})
            if iid.startswith("s3-"):
                return self.send_json({"EpisodeId": iid, "Valid": False})
            return self.send_json({}, 404)
        m = re.match(r"^/Items/([^/]+)/Similar$", path)
        if m:
            return self.send_json({"Items": uds(MOVIES[:6]), "TotalRecordCount": 6})
        m = re.match(r"^/Shows/([^/]+)/Seasons$", path)
        if m:
            seasons = [{"Id": sid, "Name": name} for sid, name in SEASONS.get(m.group(1), [])]
            return self.send_json({"Items": seasons})
        m = re.match(r"^/Shows/([^/]+)/Episodes$", path)
        if m:
            # Without a season: the whole series, as the player's queue asks for it.
            season = (query.get("seasonId") or [None])[0]
            eps = [ud(e) for e in ALL_EPISODES.get(m.group(1), []) if season is None or e.get("SeasonId") == season]
            return self.send_json({"Items": eps, "TotalRecordCount": len(eps)})
        m = re.match(r"^/Items/([^/]+)/RemoteSearch/Subtitles/([^/]+)$", path, re.I)
        if m:
            lang = unquote(m.group(2)).lower()
            if lang not in ("eng", "en"):
                return self.send_json([])
            perfect = (query.get("isPerfectMatch") or [""])[0].lower() == "true"
            return self.send_json(remote_subtitle_results(lang, perfect))
        m = re.match(r"^/(Studios|Genres)/([^/]+)$", path)
        if m:
            coll, name = m.group(1), unquote(m.group(2))
            slug = re.sub(r"[^a-z0-9]+", "-", name.lower()).strip("-")
            if coll == "Studios":
                tags = {}
                if name in STUDIO_LOGO_NAMES:
                    tags["Logo"] = f"studio-{slug}-logo"
                backs = [f"studio-{slug}-back"]
                hashes = {"Logo": {tags["Logo"]: blurhash_for(tags["Logo"])}} if "Logo" in tags else {}
                hashes["Backdrop"] = {backs[0]: blurhash_for(backs[0])}
                return self.send_json({"Name": name, "Id": f"studio-{slug}", "Type": "Studio",
                                       "ImageTags": tags, "BackdropImageTags": backs, "ImageBlurHashes": hashes})
            return self.send_json({"Name": name, "Id": f"genre-{slug}", "Type": "Genre",
                                   "ImageTags": {}, "BackdropImageTags": [], "ImageBlurHashes": {}})
        m = re.match(r"^(?:/Users/[^/]+)?/Items/([^/]+)$", path)
        if m:
            wanted = m.group(1)
            if wanted in PEOPLE:
                return self.send_json(person_dto(wanted))
            c = collection_by_id(wanted)
            if c is not None:
                return self.send_json(add_fields(ud(collection_out(c)), wanted, query))
            pl = playlist_by_id(wanted)
            if pl is not None:
                return self.send_json(add_fields(ud(playlist_out(pl)), wanted, query))
            for pool in (MOVIES, SERIES, AUDIO):
                for x in pool:
                    if x["Id"] == wanted:
                        out = ud(x)
                        if pool is not AUDIO:
                            out.setdefault("People", [])
                        return self.send_json(add_fields(out, wanted, query))
            for series_id, eps in ALL_EPISODES.items():
                for e in eps:
                    if e["Id"] == wanted:
                        out = ud(e)
                        out.setdefault("People", [])
                        return self.send_json(add_fields(out, wanted, query))
            return self.send_json({}, 404)
        m = re.match(r"^/Videos/([^/]+)/Trickplay/(\d+)/(\d+)\.jpg$", path, re.I)
        if m:
            file = os.path.join(MEDIA or "", "trickplay", m.group(2), f"{m.group(3)}.jpg")
            return self.send_file(file, "image/jpeg")
        m = re.match(r"^/Items/([^/]+)/Images/Chapter/(\d+)$", path, re.I)
        if m:
            file = os.path.join(MEDIA or "", "chapters", f"{m.group(2)}.jpg")
            return self.send_file(file, "image/jpeg")
        m = re.match(r"^/(?:Items|Users|Studios|Genres)/([^/]+)/Images/([^/]+)$", path)
        if m:
            if IMAGE_DELAY_MS > 0:
                time.sleep(IMAGE_DELAY_MS / 1000.0)
            image_id, kind = m.group(1), m.group(2)
            tag = (query.get("tag") or [image_id])[0]
            data = PNG
            if IMAGE_REAL:
                def q_int(*names):
                    for name in names:
                        vals = query.get(name)
                        if vals:
                            try:
                                v = int(vals[0])
                                if v > 0:
                                    return v
                            except ValueError:
                                pass
                    return None
                width = q_int("fillWidth", "maxWidth", "width")
                height = q_int("fillHeight", "maxHeight", "height")
                if width is None and height is None:
                    width = 320
                # Aspect as height/width for a missing dimension.
                if kind == "Backdrop":
                    h_over_w = 9.0 / 16.0
                elif kind == "Logo":
                    h_over_w = 1.0 / 3.0
                elif image_id in EPISODE_IDS:
                    h_over_w = 9.0 / 16.0
                elif image_id in AUDIO_BY_ID:
                    h_over_w = 1.0
                else:
                    h_over_w = 3.0 / 2.0
                if height is None:
                    height = max(8, int(round((width or 320) * h_over_w)))
                if width is None:
                    width = max(8, int(round((height or 320) / h_over_w)))
                data = generated_png(tag, width, height)
            self.send_response(200)
            self.cors()
            self.send_header("Content-Type", "image/png")
            self.send_header("Content-Length", str(len(data)))
            if IMAGE_REAL:
                self.send_header("Cache-Control", "public, max-age=3600")
            self.end_headers()
            try:
                if LIMITER is not None:
                    LIMITER.write(self.wfile, data)
                else:
                    self.wfile.write(data)
            except (BrokenPipeError, ConnectionResetError):
                pass
            return
        return self.send_json({}, 404)

if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, default=18097)
    parser.add_argument("--bind", default="127.0.0.1", help="0.0.0.0 to reach it from a phone on the LAN")
    parser.add_argument("--media", default=os.path.expanduser("~/Library/Caches/splice-dev-jellyfin"),
                        help="where the generated test clip lives")
    parser.add_argument("--image-delay", type=int, default=0, metavar="MS",
                        help="artificial delay before every image response")
    parser.add_argument("--slow", type=int, default=0, metavar="KBPS",
                        help="serve generated, request-sized PNGs through one shared KB/s bandwidth cap")
    parser.add_argument("--real-images", action="store_true",
                        help="serve generated, request-sized coloured PNGs instead of the 1x1 placeholder")
    parser.add_argument("--subtitle-delay-ms", type=int, default=1500, metavar="MS",
                        help="delay before a RemoteSearch subtitle download appears in PlaybackInfo/MediaStreams")
    args = parser.parse_args()
    MEDIA = args.media
    IMAGE_DELAY_MS = max(0, args.image_delay)
    IMAGE_RATE_BPS = max(0, args.slow) * 1024
    IMAGE_REAL = args.real_images or IMAGE_RATE_BPS > 0
    if IMAGE_RATE_BPS > 0:
        LIMITER = BandwidthLimiter(args.slow)
    parser.add_argument("--scale-sizes", type=float, default=1.0,
                        help="multiply the MediaSource Size PlaybackInfo reports (travel-budget testing)")
    args = parser.parse_args()
    MEDIA = args.media
    SIZE_SCALE = args.scale_sizes
    SUBTITLE_DOWNLOAD_DELAY = max(0, args.subtitle_delay_ms) / 1000.0
    make_media(MEDIA)
    try:
        loopback = ipaddress.ip_address(args.bind).is_loopback
    except ValueError:
        loopback = args.bind.lower() == "localhost"
    if not loopback:
        print(f"WARNING: binding to {args.bind} exposes the unauthenticated dev server on the network",
              file=sys.stderr, flush=True)
    print(f"Splice dev Jellyfin on http://{args.bind}:{args.port} (any username/password); media in {MEDIA}",
          flush=True)
    # The apps open many connections at once (images, then a player's ranges); the default
    # listen backlog of 5 resets some of them.
    ThreadingHTTPServer.request_queue_size = 128
    ThreadingHTTPServer.daemon_threads = True
    ThreadingHTTPServer((args.bind, args.port), Handler).serve_forever()
