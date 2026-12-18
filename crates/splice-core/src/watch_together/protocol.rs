//! Tolerant parsing and request builders for Jellyfin's SyncPlay, session and websocket APIs.
//!
//! Every incoming message is untrusted: unknown enum values, missing fields, null data, wrong
//! types and truncated JSON must all turn into `None` / `Malformed` rather than panics. Field
//! and enum lookups are case-insensitive and accept both PascalCase (what Jellyfin sends) and
//! camelCase (what some proxies/tools send).

use serde_json::{Value, json};

pub const TICKS_PER_MS: f64 = 10_000.0;
pub const TICKS_PER_SEC: f64 = 10_000_000.0;
pub const WATCH_MESSAGE_HEADER: &str = "Splice.Watch/1";

pub fn ticks_to_secs(ticks: i64) -> f64 {
    ticks as f64 / TICKS_PER_SEC
}

pub fn secs_to_ticks(secs: f64) -> i64 {
    (secs.max(0.0) * TICKS_PER_SEC).round() as i64
}

/// Case-insensitive object field lookup.
pub fn field<'a>(v: &'a Value, name: &str) -> Option<&'a Value> {
    if let Some(x) = v.get(name) {
        return Some(x);
    }
    let obj = v.as_object()?;
    obj.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, x)| x)
}

fn as_str(v: Option<&Value>) -> Option<&str> {
    v.and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

fn as_i64(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Value::String(s) => s.trim().parse::<i64>().ok().or_else(|| s.trim().parse::<f64>().ok().map(|f| f.round() as i64)),
        _ => None,
    }
}

fn as_f64(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

fn as_bool(v: Option<&Value>) -> Option<bool> {
    match v? {
        Value::Bool(b) => Some(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "1" => Some(true),
            "false" | "0" => Some(false),
            _ => None,
        },
        Value::Number(n) => Some(n.as_i64().unwrap_or(0) != 0),
        _ => None,
    }
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| !matches!(c, '_' | '-' | ' ')).flat_map(char::to_lowercase).collect()
}

/// Parses an ISO-8601-ish UTC datetime (or a numeric epoch in milliseconds) to milliseconds.
pub fn parse_datetime_ms(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<i64>() {
        // Jellyfin never serialises dates as numbers, but accept epoch ms if something does.
        return Some(n);
    }
    let sep = s.find('T').or_else(|| s.find('t')).or_else(|| s.find(' '))?;
    let date = &s[..sep];
    let mut time = &s[sep + 1..];
    let mut tz_min: i64 = 0;
    if let Some(z) = time.find(|c| c == 'Z' || c == 'z') {
        time = &time[..z];
    } else if let Some(idx) = time.rfind(|c| c == '+' || c == '-') {
        // Not the minus signs inside the date (we sliced the date off already).
        let sign = if time.as_bytes()[idx] == b'+' { 1 } else { -1 };
        let off = &time[idx + 1..];
        let (h, m) = if let Some((h, m)) = off.split_once(':') {
            (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
        } else if off.len() >= 4 {
            (off[..2].parse::<i64>().ok()?, off[2..4].parse::<i64>().ok()?)
        } else if off.len() == 2 {
            (off.parse::<i64>().ok()?, 0)
        } else {
            return None;
        };
        tz_min = sign * (h * 60 + m);
        time = &time[..idx];
    }
    let mut d = date.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    let mut tp = time.split(':');
    let hour: i64 = tp.next()?.parse().ok()?;
    let minute: i64 = tp.next()?.parse().ok()?;
    let sec_part = tp.next().unwrap_or("0");
    let (sec, frac) = match sec_part.split_once('.') {
        Some((a, b)) => (a.parse::<i64>().ok()?, b),
        None => (sec_part.parse::<i64>().ok()?, ""),
    };
    let mut ms_part = 0i64;
    if !frac.is_empty() {
        // Fractional seconds: .1 = 100 ms, .1234567 = 123 ms (7-digit ticks).
        let digits: String = frac.chars().take(3).collect();
        let padded = format!("{:0<3}", digits);
        ms_part = padded.parse::<i64>().ok()?;
    }
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || sec > 60 {
        return None;
    }
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + sec - tz_min * 60;
    Some(secs * 1000 + ms_part)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn parse_dt_field(v: &Value, names: &[&str]) -> Option<i64> {
    for n in names {
        if let Some(x) = field(v, n) {
            if let Some(s) = x.as_str().and_then(parse_datetime_ms) {
                return Some(s);
            }
            if let Some(n) = as_i64(Some(x)) {
                return Some(n);
            }
        }
    }
    None
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupState {
    Idle,
    Waiting,
    Paused,
    Playing,
}

impl GroupState {
    pub fn parse(v: Option<&Value>) -> Option<Self> {
        match v? {
            Value::String(s) => match norm(s).as_str() {
                "idle" => Some(GroupState::Idle),
                "waiting" => Some(GroupState::Waiting),
                "paused" => Some(GroupState::Paused),
                "playing" => Some(GroupState::Playing),
                _ => None,
            },
            Value::Number(n) => match n.as_i64()? {
                0 => Some(GroupState::Idle),
                1 => Some(GroupState::Waiting),
                2 => Some(GroupState::Paused),
                3 => Some(GroupState::Playing),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GroupState::Idle => "Idle",
            GroupState::Waiting => "Waiting",
            GroupState::Paused => "Paused",
            GroupState::Playing => "Playing",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackCommand {
    Unpause,
    Pause,
    Stop,
    Seek,
}

impl PlaybackCommand {
    pub fn parse(v: Option<&Value>) -> Option<Self> {
        match v? {
            Value::String(s) => match norm(s).as_str() {
                "unpause" => Some(PlaybackCommand::Unpause),
                "pause" => Some(PlaybackCommand::Pause),
                "stop" => Some(PlaybackCommand::Stop),
                "seek" => Some(PlaybackCommand::Seek),
                _ => None,
            },
            Value::Number(n) => match n.as_i64()? {
                0 => Some(PlaybackCommand::Unpause),
                1 => Some(PlaybackCommand::Pause),
                2 => Some(PlaybackCommand::Stop),
                3 => Some(PlaybackCommand::Seek),
                _ => None,
            },
            _ => None,
        }
    }
}

/// Server-scheduled command pushed over `SyncPlayCommand`.
#[derive(Clone, Debug, PartialEq)]
pub struct SendCommand {
    pub group_id: String,
    pub playlist_item_id: String,
    /// UTC milliseconds at which every client should execute the command.
    pub when_ms: f64,
    pub position_ticks: i64,
    pub command: PlaybackCommand,
    /// UTC milliseconds when the server emitted this command.
    pub emitted_at_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupInfo {
    pub group_id: String,
    pub group_name: String,
    pub state: GroupState,
    pub participants: Vec<String>,
    pub last_updated_ms: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueItem {
    pub item_id: String,
    pub playlist_item_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueUpdate {
    pub reason: String,
    pub last_update_ms: Option<i64>,
    pub playlist: Vec<QueueItem>,
    pub playing_index: usize,
    pub start_position_ticks: i64,
    pub is_playing: bool,
    pub shuffle: Option<String>,
    pub repeat: Option<String>,
}

impl QueueUpdate {
    pub fn playing_item(&self) -> Option<&QueueItem> {
        self.playlist.get(self.playing_index)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum GroupUpdate {
    UserJoined { group_id: String, user: String },
    UserLeft { group_id: String, user: String },
    GroupJoined { group_id: String, info: GroupInfo },
    GroupLeft { group_id: String },
    StateUpdate { group_id: String, state: GroupState, reason: Option<String> },
    PlayQueue { group_id: String, queue: QueueUpdate },
    NotInGroup,
    GroupDoesNotExist,
    LibraryAccessDenied,
    /// A server-side join rejection (newer Jellyfin / proxy variants).
    JoinGroupDenied,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Inbound {
    Command(SendCommand),
    GroupUpdate(GroupUpdate),
    /// A `GeneralCommand DisplayMessage` carrying a Splice side-channel message.
    PeerMessage { header: String, text: String },
    KeepAlive,
    Ignore { kind: String },
    Malformed(String),
}

/// Parses one websocket text frame. Never fails: every error becomes `Inbound::Malformed`.
pub fn parse_ws_message(text: &str) -> Inbound {
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return Inbound::Malformed(e.to_string()),
    };
    parse_ws_value(&v)
}

pub fn parse_ws_value(v: &Value) -> Inbound {
    let kind = field(v, "MessageType")
        .and_then(|x| {
            x.as_str().map(|s| s.to_string()).or_else(|| {
                let n = as_i64(Some(x))?;
                Some(match n {
                    0 => "ForceKeepAlive".into(),
                    1 => "GeneralCommand".into(),
                    2 => "UserDataChanged".into(),
                    3 => "Sessions".into(),
                    4 => "Play".into(),
                    5 => "SyncPlayCommand".into(),
                    6 => "SyncPlayGroupUpdate".into(),
                    7 => "Playstate".into(),
                    8 => "RestartRequired".into(),
                    9 => "ServerShuttingDown".into(),
                    10 => "ServerRestarting".into(),
                    11 => "LibraryChanged".into(),
                    31 => "KeepAlive".into(),
                    other => format!("#{other}"),
                })
            })
        })
        .unwrap_or_default();
    let data = field(v, "Data").unwrap_or(&Value::Null);
    match norm(&kind).as_str() {
        "syncplaycommand" => match parse_command(data) {
            Some(c) => Inbound::Command(c),
            None => Inbound::Malformed(format!("bad SyncPlayCommand: {data}")),
        },
        "syncplaygroupupdate" => match parse_group_update(data) {
            Some(u) => Inbound::GroupUpdate(u),
            None => Inbound::Malformed(format!("bad SyncPlayGroupUpdate: {data}")),
        },
        "generalcommand" => {
            let name = as_str(field(data, "Name")).unwrap_or("");
            if norm(name) == "displaymessage" {
                let args = field(data, "Arguments").unwrap_or(&Value::Null);
                let header = as_str(field(args, "Header")).unwrap_or("").to_string();
                let text = as_str(field(args, "Text")).unwrap_or("").to_string();
                if header.starts_with("Splice.Watch/") {
                    return Inbound::PeerMessage { header, text };
                }
            }
            Inbound::Ignore { kind }
        }
        "keepalive" | "forcekeepalive" => Inbound::KeepAlive,
        "" => {
            // Tolerate a bare command/update frame if MessageType is missing.
            if let Some(c) = parse_command(data) {
                Inbound::Command(c)
            } else if let Some(u) = parse_group_update(data) {
                Inbound::GroupUpdate(u)
            } else {
                Inbound::Malformed("missing MessageType".into())
            }
        }
        _ => Inbound::Ignore { kind },
    }
}

pub fn parse_command(data: &Value) -> Option<SendCommand> {
    let group_id = as_str(field(data, "GroupId")).map(str::to_string)?;
    let playlist_item_id = as_str(field(data, "PlaylistItemId")).unwrap_or("").to_string();
    let command = PlaybackCommand::parse(field(data, "Command"))?;
    let when_ms = parse_dt_field(data, &["When"])? as f64;
    let emitted_at_ms = parse_dt_field(data, &["EmittedAt"]).map(|v| v as f64).unwrap_or(when_ms);
    let position_ticks = as_i64(field(data, "PositionTicks")).unwrap_or(0);
    Some(SendCommand { group_id, playlist_item_id, when_ms, position_ticks, command, emitted_at_ms })
}

pub fn parse_group_info(data: &Value) -> Option<GroupInfo> {
    let group_id = as_str(field(data, "GroupId")).map(str::to_string)?;
    let group_name = as_str(field(data, "GroupName")).unwrap_or("Watch Together").to_string();
    let state = GroupState::parse(field(data, "State")).unwrap_or(GroupState::Idle);
    let participants = field(data, "Participants")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let last_updated_ms = parse_dt_field(data, &["LastUpdatedAt"]);
    Some(GroupInfo { group_id, group_name, state, participants, last_updated_ms })
}

pub fn parse_queue_update(data: &Value) -> Option<QueueUpdate> {
    let reason = as_str(field(data, "Reason")).unwrap_or("").to_string();
    let last_update_ms = parse_dt_field(data, &["LastUpdate"]);
    let playlist = field(data, "Playlist")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| {
                    let item_id = as_str(field(x, "ItemId")).map(str::to_string)?;
                    let playlist_item_id = as_str(field(x, "PlaylistItemId")).map(str::to_string)?;
                    Some(QueueItem { item_id, playlist_item_id })
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let playing_index = as_i64(field(data, "PlayingItemIndex")).unwrap_or(0).max(0) as usize;
    let start_position_ticks = as_i64(field(data, "StartPositionTicks")).unwrap_or(0);
    let is_playing = as_bool(field(data, "IsPlaying")).unwrap_or(false);
    let shuffle = as_str(field(data, "ShuffleMode")).map(str::to_string);
    let repeat = as_str(field(data, "RepeatMode")).map(str::to_string);
    Some(QueueUpdate { reason, last_update_ms, playlist, playing_index, start_position_ticks, is_playing, shuffle, repeat })
}

pub fn parse_group_update(data: &Value) -> Option<GroupUpdate> {
    let group_id = as_str(field(data, "GroupId")).unwrap_or("").to_string();
    let ty = field(data, "Type")?;
    let inner = field(data, "Data").unwrap_or(&Value::Null);
    let type_name = match ty {
        Value::String(s) => norm(s),
        Value::Number(n) => match n.as_i64()? {
            0 => "userjoined".into(),
            1 => "userleft".into(),
            2 => "groupjoined".into(),
            3 => "groupleft".into(),
            4 => "stateupdate".into(),
            5 => "playqueue".into(),
            6 => "notingroup".into(),
            7 => "groupdoesnotexist".into(),
            8 => "libraryaccessdenied".into(),
            _ => return None,
        },
        _ => return None,
    };
    match type_name.as_str() {
        "userjoined" => {
            let user = as_str(Some(inner)).map(str::to_string).or_else(|| as_str(field(inner, "UserName")).map(str::to_string)).unwrap_or_default();
            Some(GroupUpdate::UserJoined { group_id, user })
        }
        "userleft" => {
            let user = as_str(Some(inner)).map(str::to_string).or_else(|| as_str(field(inner, "UserName")).map(str::to_string)).unwrap_or_default();
            Some(GroupUpdate::UserLeft { group_id, user })
        }
        "groupjoined" => {
            let mut info = parse_group_info(inner).or_else(|| parse_group_info(data))?;
            if info.group_id.is_empty() { info.group_id = group_id.clone(); }
            Some(GroupUpdate::GroupJoined { group_id: if group_id.is_empty() { info.group_id.clone() } else { group_id }, info })
        }
        "groupleft" => Some(GroupUpdate::GroupLeft { group_id }),
        "stateupdate" => {
            let state = GroupState::parse(field(inner, "State"))?;
            let reason = as_str(field(inner, "Reason")).map(str::to_string);
            Some(GroupUpdate::StateUpdate { group_id, state, reason })
        }
        "playqueue" => Some(GroupUpdate::PlayQueue { group_id, queue: parse_queue_update(inner)? }),
        "notingroup" => Some(GroupUpdate::NotInGroup),
        "groupdoesnotexist" => Some(GroupUpdate::GroupDoesNotExist),
        "libraryaccessdenied" => Some(GroupUpdate::LibraryAccessDenied),
        "joingroupdenied" | "joindenied" | "groupjoindenied" => Some(GroupUpdate::JoinGroupDenied),
        _ => None,
    }
}

/// One session from `GET /Sessions`, reduced to what Watch Together needs.
#[derive(Clone, Debug, PartialEq)]
pub struct SessionInfo {
    pub id: String,
    pub device_id: String,
    pub client: String,
    pub user_name: String,
    pub user_id: String,
    pub image_tag: Option<String>,
    pub item_id: Option<String>,
    pub position_ticks: Option<i64>,
    pub paused: Option<bool>,
    pub play_session_id: Option<String>,
    pub item_title: Option<String>,
    pub item_kind: Option<String>,
    pub series_name: Option<String>,
    pub season: Option<i64>,
    pub episode: Option<i64>,
}

pub fn parse_session(v: &Value) -> Option<SessionInfo> {
    let id = as_str(field(v, "Id")).unwrap_or("").to_string();
    if id.is_empty() {
        return None;
    }
    let now = field(v, "NowPlayingItem");
    let state = field(v, "PlayState").unwrap_or(&Value::Null);
    Some(SessionInfo {
        id,
        device_id: as_str(field(v, "DeviceId")).unwrap_or("").to_string(),
        client: as_str(field(v, "Client")).unwrap_or("").to_string(),
        user_name: as_str(field(v, "UserName")).unwrap_or("").to_string(),
        user_id: as_str(field(v, "UserId")).unwrap_or("").to_string(),
        image_tag: as_str(field(v, "UserPrimaryImageTag")).map(str::to_string),
        item_id: now.and_then(|n| as_str(field(n, "Id"))).map(str::to_string),
        position_ticks: as_i64(field(state, "PositionTicks")),
        paused: as_bool(field(state, "IsPaused")),
        play_session_id: as_str(field(state, "PlaySessionId")).map(str::to_string),
        item_title: now.and_then(|n| as_str(field(n, "Name"))).map(str::to_string),
        item_kind: now.and_then(|n| as_str(field(n, "Type"))).map(str::to_string),
        series_name: now.and_then(|n| as_str(field(n, "SeriesName"))).map(str::to_string),
        season: now.and_then(|n| as_i64(field(n, "ParentIndexNumber"))),
        episode: now.and_then(|n| as_i64(field(n, "IndexNumber"))),
    })
}

pub fn parse_sessions(v: &Value) -> Vec<SessionInfo> {
    let list = v.as_array().or_else(|| field(v, "Items").and_then(Value::as_array));
    list.map(|a| a.iter().filter_map(parse_session).collect()).unwrap_or_default()
}

pub fn parse_groups(v: &Value) -> Vec<GroupInfo> {
    let list = v.as_array().or_else(|| field(v, "Items").and_then(Value::as_array));
    list.map(|a| a.iter().filter_map(parse_group_info).collect()).unwrap_or_default()
}

/// One side-channel heartbeat carried in a `DisplayMessage` general command. Peers exchange
/// their group, item, position and clock so Splice clients can detect desync that SyncPlay's
/// commands missed while still degrading to plain SyncPlay when no peers answer.
#[derive(Clone, Debug, PartialEq)]
pub struct PeerHeartbeat {
    pub seq: u64,
    pub device_id: String,
    pub user_name: String,
    pub group_id: Option<String>,
    pub playlist_item_id: Option<String>,
    pub item_id: Option<String>,
    pub position_ticks: i64,
    pub paused: bool,
    pub buffering: bool,
    pub rate: f64,
    pub duration_secs: f64,
    /// Server UTC milliseconds (estimated by the sender) when the heartbeat was created.
    pub server_time_ms: f64,
}

impl PeerHeartbeat {
    pub fn to_json(&self) -> String {
        json!({
            "v": 1,
            "seq": self.seq,
            "deviceId": self.device_id,
            "user": self.user_name,
            "groupId": self.group_id,
            "playlistItemId": self.playlist_item_id,
            "itemId": self.item_id,
            "positionTicks": self.position_ticks,
            "paused": self.paused,
            "buffering": self.buffering,
            "rate": self.rate,
            "duration": self.duration_secs,
            "serverTime": self.server_time_ms,
        }).to_string()
    }

    pub fn parse(text: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(text).ok()?;
        let device_id = as_str(field(&v, "deviceId"))?.to_string();
        let seq = as_i64(field(&v, "seq")).unwrap_or(0).max(0) as u64;
        let server_time_ms = as_f64(field(&v, "serverTime"))?;
        if !server_time_ms.is_finite() {
            return None;
        }
        let rate = as_f64(field(&v, "rate")).unwrap_or(1.0);
        Some(PeerHeartbeat {
            seq,
            device_id,
            user_name: as_str(field(&v, "user")).unwrap_or("").to_string(),
            group_id: as_str(field(&v, "groupId")).map(str::to_string),
            playlist_item_id: as_str(field(&v, "playlistItemId")).map(str::to_string),
            item_id: as_str(field(&v, "itemId")).map(str::to_string),
            position_ticks: as_i64(field(&v, "positionTicks")).unwrap_or(0),
            paused: as_bool(field(&v, "paused")).unwrap_or(true),
            buffering: as_bool(field(&v, "buffering")).unwrap_or(false),
            rate: if rate.is_finite() && (0.1..=8.0).contains(&rate) { rate } else { 1.0 },
            duration_secs: as_f64(field(&v, "duration")).unwrap_or(0.0).max(0.0),
            server_time_ms,
        })
    }
}

/// Parses `/GetUtcTime` into the sample's server-side timestamps (local t0/t3 are measured by
/// the transport around the request).
pub fn parse_utc_time(v: &Value) -> Option<(i64, i64)> {
    let received = parse_dt_field(v, &["RequestReceptionTime"])?;
    let sent = parse_dt_field(v, &["ResponseTransmissionTime"])?;
    if sent < received {
        return None;
    }
    Some((received, sent))
}

/// Formats UTC milliseconds as an ISO-8601 timestamp with a trailing Z, as Jellyfin's DateTime
/// model binder expects for `Ready`/`Buffering` requests.
pub fn format_datetime_ms(ms: i64) -> String {
    let secs = ms.div_euclid(1000);
    let millis = ms.rem_euclid(1000);
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    let (h, mi, s) = (sod / 3600, (sod % 3600) / 60, sod % 60);
    format!("{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}.{millis:03}Z")
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}
