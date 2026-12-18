//! The Watch Together state machine.
//!
//! The engine is deliberately free of network and player dependencies. The host feeds it:
//! - a monotonic local time on every `tick` (virtual time in tests),
//! - the decoder's current [`PlayerReport`],
//! - HTTP results and websocket messages via [`Engine::on_http`] / [`Engine::on_ws_text`] /
//!   [`Engine::on_ws_connected`] / [`Engine::on_ws_disconnected`],
//! and executes the returned [`Effect`]s (HTTP calls, websocket lifecycle, player commands).
//!
//! Jellyfin's SyncPlay is treated as unreliable at every step: commands can arrive late,
//! duplicated, reordered or not at all; group updates can be missed; the websocket can drop;
//! requests can fail. The engine deduplicates by EmittedAt/command identity, schedules commands
//! on the synchronised server clock, compensates when a scheduled command has already passed,
//! corrects drift with a rate nudge first and a hard seek only when needed, verifies and retries
//! its own requests, reconciles against every GroupUpdate, times out stuck Waiting/Buffering
//! states, and uses Splice-to-Splice session messages as a fallback consensus channel.

use super::clock::{ClockSample, ClockSync};
use super::protocol::{
    self, GroupInfo as ProtoGroupInfo, GroupState, GroupUpdate, Inbound, PeerHeartbeat,
    PlaybackCommand, QueueUpdate, SendCommand, SessionInfo, WATCH_MESSAGE_HEADER,
    format_datetime_ms, secs_to_ticks, ticks_to_secs,
};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};

pub use super::protocol::GroupInfo;

/// Tunables, all in milliseconds unless noted. The defaults favour responsiveness while keeping
/// corrections invisible (rate nudges) instead of jumpy (frequent seeks).
#[derive(Clone, Debug)]
pub struct EngineConfig {
    pub clock_burst_samples: u32,
    pub clock_burst_gap_ms: f64,
    pub clock_resync_ms: f64,
    pub heartbeat_interval_ms: f64,
    pub sessions_poll_ms: f64,
    pub request_timeout_ms: f64,
    pub http_deadline_ms: f64,
    pub max_retries: u32,
    /// Below this error no correction is made and any active rate nudge returns to 1x.
    pub deadband_ms: f64,
    /// Error at which a gentle playback-rate correction starts (and ends below deadband).
    pub rate_threshold_ms: f64,
    /// Error that triggers a hard seek (after a short confirmation).
    pub seek_threshold_ms: f64,
    /// Very large errors seek immediately without waiting for confirmation.
    pub hard_seek_ms: f64,
    /// Time over which a rate nudge is meant to erase the current error.
    pub rate_horizon_ms: f64,
    /// Maximum rate deviation (3% sounds imperceptible next to a 1% pitch change).
    pub max_rate_delta: f64,
    /// Wait after a seek before trusting the decoder position again.
    pub seek_cooldown_ms: f64,
    /// How long to ignore stale server state when a Splice peer reports a consistent consensus.
    pub peer_authority_grace_ms: f64,
    pub peer_confirm_ms: f64,
    pub peer_repair_threshold_ms: f64,
    pub peer_stale_ms: f64,
    /// How long to wait in Waiting before forcing the group to resume.
    pub wait_watchdog_ms: f64,
    pub ready_retry_ms: f64,
    /// How long a local buffer must last before telling the group (debounces blips).
    pub buffering_debounce_ms: f64,
    pub buffering_report_min_gap_ms: f64,
    /// After this long buffering we stop blocking the group via SetIgnoreWait.
    pub buffering_ignore_wait_ms: f64,
    /// Reconnect backoff schedule.
    pub ws_backoff_ms: Vec<f64>,
    /// How old a synchronised clock may be before health reports reconnecting.
    pub ws_silence_ms: f64,
    /// Grace window after any engine-issued player command in which buffering is treated as our
    /// own (seek/cache) churn and is never reported to the group.
    pub self_cause_suppress_ms: f64,
    /// Sliding window for the median-smoothed drift estimate.
    pub drift_window_ms: f64,
    /// Smoothed drift below this ends an active rate nudge (hysteresis).
    pub drift_rate_exit_ms: f64,
    /// Sustained drift above the hard-seek threshold needed before the UI says "Catching up…".
    pub catching_up_ms: f64,
    /// Minimum time a UI status label stays up before switching.
    pub label_min_dwell_ms: f64,
    /// Group list polling interval while the popover is open and we are not in a group.
    pub groups_poll_ms: f64,
    /// How long a remote participant must look buffering before the others hear about it.
    pub remote_buffer_toast_ms: f64,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            clock_burst_samples: 4,
            clock_burst_gap_ms: 120.0,
            clock_resync_ms: 15_000.0,
            heartbeat_interval_ms: 450.0,
            sessions_poll_ms: 2_500.0,
            request_timeout_ms: 3_500.0,
            http_deadline_ms: 6_500.0,
            max_retries: 3,
            deadband_ms: 25.0,
            rate_threshold_ms: 80.0,
            seek_threshold_ms: 450.0,
            hard_seek_ms: 1_200.0,
            rate_horizon_ms: 2_000.0,
            max_rate_delta: 0.03,
            seek_cooldown_ms: 1_500.0,
            peer_authority_grace_ms: 3_500.0,
            peer_confirm_ms: 1_000.0,
            peer_repair_threshold_ms: 550.0,
            peer_stale_ms: 3_000.0,
            wait_watchdog_ms: 12_000.0,
            ready_retry_ms: 2_500.0,
            buffering_debounce_ms: 1_000.0,
            buffering_report_min_gap_ms: 1_500.0,
            buffering_ignore_wait_ms: 9_000.0,
            ws_backoff_ms: vec![400.0, 800.0, 1_500.0, 3_000.0, 6_000.0, 12_000.0],
            ws_silence_ms: 45_000.0,
            self_cause_suppress_ms: 2_500.0,
            drift_window_ms: 1_500.0,
            drift_rate_exit_ms: 25.0,
            catching_up_ms: 2_000.0,
            label_min_dwell_ms: 800.0,
            groups_poll_ms: 2_000.0,
            remote_buffer_toast_ms: 1_000.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub device_id: String,
    pub user_id: String,
    pub user_name: String,
    pub session_id: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerReport {
    pub item_id: Option<String>,
    pub position: f64,
    pub duration: f64,
    pub paused: bool,
    pub loaded: bool,
    pub buffering: bool,
    pub rate: f64,
    pub ended: bool,
}

impl PlayerReport {
    pub fn has_item(&self, item: &str) -> bool {
        self.item_id.as_deref().is_some_and(|i| eq_id(i, item))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayerCommand {
    Load { item_id: String, position: f64, paused: bool },
    Seek { position: f64 },
    Play,
    Pause,
    SetRate(f64),
    Stop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpRequest {
    pub id: u64,
    pub kind: HttpKind,
    pub method: String,
    pub path: String,
    pub body: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum HttpKind {
    UtcTime,
    CreateGroup { name: String },
    JoinGroup { group_id: String },
    LeaveGroup,
    ListGroups,
    GetGroup { group_id: String },
    Pause,
    Unpause,
    Stop,
    Seek { ticks: i64 },
    SetNewQueue { queue: Vec<String>, position: usize, start_ticks: i64 },
    SetPlaylistItem { playlist_item_id: String },
    NextItem { playlist_item_id: String },
    PreviousItem { playlist_item_id: String },
    Buffering { when_ms: f64, position_ticks: i64, is_playing: bool, playlist_item_id: String },
    Ready { when_ms: f64, position_ticks: i64, is_playing: bool, playlist_item_id: String },
    Ping { ping_ms: i64 },
    SetIgnoreWait { ignore: bool },
    GetSessions,
    SendMessage { session_id: String, header: String, text: String },
}

#[derive(Clone, Debug)]
pub enum Effect {
    Http(HttpRequest),
    WsConnect,
    WsClose,
    Player(PlayerCommand),
}

#[derive(Clone, Debug, PartialEq)]
pub struct HttpOutcome {
    pub result: Result<Value, String>,
    pub status: Option<u16>,
    /// Present for `/GetUtcTime` responses; measured by the transport around the call.
    pub clock_sample: Option<ClockSample>,
}

impl HttpOutcome {
    pub fn ok(body: Value) -> Self {
        HttpOutcome { result: Ok(body), status: Some(200), clock_sample: None }
    }

    pub fn err(message: impl Into<String>, status: Option<u16>) -> Self {
        HttpOutcome { result: Err(message.into()), status, clock_sample: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SyncHealth {
    #[default]
    Idle,
    Connecting,
    Synced,
    Adjusting,
    Recovering,
    Degraded,
}

impl SyncHealth {
    pub fn label(self) -> &'static str {
        match self {
            SyncHealth::Idle => "Not in a group",
            SyncHealth::Connecting => "Connecting",
            SyncHealth::Synced => "In sync",
            SyncHealth::Adjusting => "Adjusting",
            SyncHealth::Recovering => "Recovering",
            SyncHealth::Degraded => "Degraded",
        }
    }
}


#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum UiLabelKind {
    #[default]
    None,
    WatchingTogether,
    CatchingUp,
    WaitingFor,
    Reconnecting,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct UiLabel {
    pub kind: UiLabelKind,
    pub text: String,
}

impl UiLabel {
    pub fn watching_with(participants: &[String], me: &str) -> Self {
        let mut others: Vec<&String> = participants.iter()
            .filter(|p| !p.eq_ignore_ascii_case(me))
            .collect();
        others.sort();
        others.dedup();
        let text = if others.len() == 1 {
            format!("Watching with {}", others[0])
        } else if participants.len() > 1 {
            format!("{} watching", participants.len())
        } else {
            "Watching together".into()
        };
        UiLabel { kind: UiLabelKind::WatchingTogether, text }
    }
}

/// One active watch party for the join list, enriched with what the participants are watching.
#[derive(Clone, Debug, PartialEq)]
pub struct PersonInfo {
    pub name: String,
    pub user_id: Option<String>,
    pub image_tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GroupRow {
    pub group_id: String,
    pub group_name: String,
    pub state: GroupState,
    pub participants: Vec<String>,
    pub people: Vec<PersonInfo>,
    pub title: String,
    pub subtitle: String,
    pub paused: bool,
    pub watching: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PeerStatus {
    pub user_name: String,
    pub device_id: String,
    pub in_group: bool,
    pub paused: bool,
    pub buffering: bool,
    pub position: f64,
    pub heartbeat_server_ms: f64,
    pub score: u32,
    pub fresh: bool,
    pub drift_ms: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub started: bool,
    pub in_group: bool,
    pub group_id: Option<String>,
    pub group_name: String,
    pub group_state: GroupState,
    pub participants: Vec<String>,
    pub people: Vec<PersonInfo>,
    pub peers: Vec<PeerStatus>,
    pub health: SyncHealth,
    pub offset_ms: f64,
    pub rtt_ms: f64,
    pub clock_samples: usize,
    pub clock_synced: bool,
    pub ws_connected: bool,
    pub ws_attempts: u32,
    pub drift_ms: f64,
    pub rate: f64,
    pub paused: bool,
    pub buffering: bool,
    pub pending_requests: usize,
    pub watchdog_actions: u32,
    pub peer_repairs: u32,
    pub malformed: u32,
    pub error: Option<String>,
    /// Stable, human status label (with hysteresis/minimum dwell).
    pub label: UiLabel,
    /// Active watch parties for the popover join list (ghost groups filtered out).
    pub groups: Vec<GroupRow>,
    /// Whether at least one group-list answer has arrived (cached data exists).
    pub groups_loaded: bool,
    /// Whether the group list is being fetched/refreshed right now.
    pub groups_loading: bool,
    /// First-load spinner is due (no cache yet and the request has taken ~300 ms).
    pub groups_spinner: bool,
    /// Diagnostics (never shown unless the developer overlay is enabled).
    pub raw_drift_ms: f64,
    pub smoothed_drift_ms: f64,
    pub last_correction: Option<(String, f64, f64)>,
    pub seeks: u32,
    pub nudges: u32,
    pub dropped_dupes_stale: u32,
    pub retries: u32,
    pub buffering_reports: u32,
    pub buffering_suppressed: u32,
    pub clock_jitter_ms: f64,
    pub local_rate: f64,
}

/// A one-shot event the host turns into a transient player pill/toast (and the harness counts).
#[derive(Clone, Debug, PartialEq)]
pub enum WatchEvent {
    /// A real failure (join/create/list/request/connection); shown as a one-shot toast.
    Failure(String),
    /// Another participant paused playback. `who` is only set when unambiguous.
    Paused { who: Option<String> },
    /// Another participant resumed playback. `who` is only set when unambiguous.
    Resumed { who: Option<String> },
    /// Another participant is still buffering after the debounce. Sticky until ended.
    Buffering { who: Option<String> },
    /// The remote buffering episode ended; dismiss the buffering toast without a "resumed".
    BufferingEnded,
}

fn eq_id(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn same_id(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => !a.is_empty() && eq_id(a, b),
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct CmdKey {
    command: PlaybackCommand,
    playlist_item_id: String,
    when_ms: i64,
    emitted_at_ms: i64,
    position_ticks: i64,
}

impl CmdKey {
    fn from(c: &SendCommand) -> Self {
        CmdKey {
            command: c.command,
            playlist_item_id: c.playlist_item_id.to_ascii_lowercase(),
            when_ms: c.when_ms.round() as i64,
            emitted_at_ms: c.emitted_at_ms.round() as i64,
            position_ticks: c.position_ticks,
        }
    }
}

#[derive(Clone, Debug)]
struct PendingCommand {
    key: CmdKey,
    cmd: SendCommand,
    item_id: Option<String>,
    execute_at_local: f64,
}

#[derive(Clone, Debug)]
struct Anchor {
    item_id: String,
    playlist_item_id: String,
    when_ms: f64,
    position_ticks: i64,
    playing: bool,
    #[allow(dead_code)]
    set_at: f64,
}

#[derive(Clone, Debug, Default)]
struct DriftState {
    rate: f64,
    direction: i8,
    seek_votes: u32,
    paused_since: Option<f64>,
    playing_while_paused_since: Option<f64>,
    last_seek_at: f64,
    suppress_until: f64,
    over_seek_since: Option<f64>,
}

impl DriftState {
    fn reset_rate(&mut self) {
        self.rate = 1.0;
        self.direction = 0;
        self.seek_votes = 0;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Ack {
    Immediate,
    Playback(PlaybackCommand),
    Join(String),
}

#[derive(Clone, Debug)]
struct Inflight {
    kind: HttpKind,
    attempts: u32,
    deadline: f64,
}

#[derive(Clone, Debug)]
struct AckWaiter {
    kind: HttpKind,
    ack: Ack,
    attempts: u32,
    deadline: f64,
}

#[derive(Clone, Debug)]
struct Retry {
    at: f64,
    inflight: Inflight,
}

#[derive(Clone, Debug)]
struct Peer {
    heartbeat: PeerHeartbeat,
    received_at: f64,
    score: u32,
    last_seq: u64,
}

#[derive(Clone, Debug)]
struct DirSession {
    session_id: String,
    device_id: String,
    user_id: String,
    user_name: String,
    image_tag: Option<String>,
    seen_at: f64,
    item_id: Option<String>,
    item_title: Option<String>,
    item_kind: Option<String>,
    series_name: Option<String>,
    season: Option<i64>,
    episode: Option<i64>,
    paused: bool,
}

#[derive(Clone, Debug)]
struct Verify {
    kind: HttpKind,
    #[allow(dead_code)]
    ack: Ack,
    attempts: u32,
    created_at: f64,
}

pub struct Engine {
    cfg: EngineConfig,
    identity: Identity,
    now: f64,
    started: bool,
    ws_connected: bool,
    ws_connecting: bool,
    ws_attempt: u32,
    next_ws_at: f64,
    last_ws_event_at: f64,

    clock: ClockSync,
    clock_burst: u32,
    clock_in_flight: bool,
    next_clock_at: f64,

    in_group: bool,
    group: Option<ProtoGroupInfo>,
    group_state: GroupState,
    /// Last authoritative state from the server's group updates (commands don't move it).
    confirmed_state: GroupState,
    group_state_since: f64,
    desired_group: Option<String>,
    leaving: bool,
    last_server_update: f64,

    queue: Option<QueueUpdate>,
    anchor: Option<Anchor>,
    pending: Option<PendingCommand>,
    last_cmd: Option<(CmdKey, SendCommand)>,
    seen_keys: VecDeque<CmdKey>,
    max_emitted: Option<f64>,

    player: PlayerReport,
    drift: DriftState,
    pause_requested_until: f64,
    last_cmd_apply_at: f64,
    last_load_request_at: f64,
    last_load_item: Option<String>,
    last_drift_ms: f64,

    inflight: HashMap<u64, Inflight>,
    retries: Vec<Retry>,
    ack_waiters: Vec<AckWaiter>,
    next_req_id: u64,
    pending_leave: bool,

    ready_generation: u64,
    last_ready_at: f64,
    last_ready_generation: u64,


    buffering_since: Option<f64>,
    buffering_reported: bool,
    last_buffer_report_at: f64,
    ignore_wait: bool,

    wait_watchdog_actions: u32,
    watchdog_attempts: u32,

    groups: Vec<ProtoGroupInfo>,
    groups_loading: bool,
    groups_loaded: bool,
    groups_first_request_at: Option<f64>,
    group_refresh_at: Option<f64>,

    peers: HashMap<String, Peer>,
    dir: HashMap<String, DirSession>,
    sessions_all: HashMap<String, DirSession>,
    own_session_id: Option<String>,
    own_image_tag: Option<String>,
    sessions_in_flight: bool,
    next_sessions_poll: f64,
    next_heartbeat: f64,
    heartbeat_seq: u64,
    peer_mismatch_since: Option<f64>,
    last_peer_repair_at: f64,
    peer_repairs: u32,

    malformed: u32,
    error: Option<String>,
    events: VecDeque<WatchEvent>,
    /// While our own Pause/Unpause request is in flight, its echoed group update is not remote.
    own_pause_until: f64,
    own_unpause_until: f64,
    /// Remote buffering seen in Waiting/Buffer, when it started, and whether we raised its toast.
    remote_buffer_since: Option<f64>,
    remote_buffer_notified: bool,

    // ── polish: self-cause suppression, drift filter, stable labels, group rows ──
    self_caused_until: f64,
    buffering_episode_counted: bool,
    drift_samples: VecDeque<(f64, f64)>,
    raw_drift_ms: f64,
    smoothed_drift_ms: f64,
    catching_drift_since: Option<f64>,
    catching_clear_since: Option<f64>,
    waiting_label_since: Option<f64>,
    reconnect_since: Option<f64>,
    ui_label: UiLabel,
    ui_label_since: f64,
    last_state_reason: Option<String>,
    joining_group: Option<String>,
    join_attempts: u32,
    ui_open: bool,
    next_groups_poll_at: f64,
    one_shot_ready_at: Option<f64>,
    last_oneshot_ready_at: f64,
    last_correction: Option<(String, f64, f64)>,
    seek_count: u32,
    nudge_count: u32,
    dropped_dupes_stale: u32,
    retry_count: u32,
    buffering_reports: u32,
    buffering_suppressed: u32,
    local_rate: f64,
    verify_queue: Vec<Verify>,
}

impl Engine {
    pub fn new(identity: Identity, cfg: EngineConfig) -> Self {
        Engine {
            cfg,
            identity,
            now: 0.0,
            started: false,
            ws_connected: false,
            ws_connecting: false,
            ws_attempt: 0,
            next_ws_at: 0.0,
            last_ws_event_at: 0.0,
            clock: ClockSync::new(),
            clock_burst: 0,
            clock_in_flight: false,
            next_clock_at: f64::INFINITY,
            in_group: false,
            group: None,
            group_state: GroupState::Idle,
            confirmed_state: GroupState::Idle,
            group_state_since: 0.0,
            desired_group: None,
            leaving: false,
            last_server_update: 0.0,
            queue: None,
            anchor: None,
            pending: None,
            last_cmd: None,
            seen_keys: VecDeque::new(),
            max_emitted: None,
            player: PlayerReport::default(),
            drift: DriftState { rate: 1.0, ..DriftState::default() },
            pause_requested_until: 0.0,
            last_cmd_apply_at: f64::NEG_INFINITY,
            last_load_request_at: f64::NEG_INFINITY,
            last_load_item: None,
            last_drift_ms: 0.0,
            inflight: HashMap::new(),
            retries: Vec::new(),
            ack_waiters: Vec::new(),
            next_req_id: 1,
            pending_leave: false,
            ready_generation: 0,
            last_ready_at: f64::NEG_INFINITY,
            last_ready_generation: 0,

            buffering_since: None,
            buffering_reported: false,
            last_buffer_report_at: f64::NEG_INFINITY,
            ignore_wait: false,
            wait_watchdog_actions: 0,
            watchdog_attempts: 0,
            groups: Vec::new(),
            groups_loading: false,
            groups_loaded: false,
            groups_first_request_at: None,
            group_refresh_at: None,
            peers: HashMap::new(),
            dir: HashMap::new(),
            sessions_all: HashMap::new(),
            own_session_id: None,
            own_image_tag: None,
            sessions_in_flight: false,
            next_sessions_poll: f64::INFINITY,
            next_heartbeat: f64::INFINITY,
            heartbeat_seq: 0,
            peer_mismatch_since: None,
            last_peer_repair_at: f64::NEG_INFINITY,
            peer_repairs: 0,
            malformed: 0,
            error: None,
            events: VecDeque::new(),
            own_pause_until: 0.0,
            own_unpause_until: 0.0,
            remote_buffer_since: None,
            remote_buffer_notified: false,
            self_caused_until: 0.0,
            buffering_episode_counted: false,
            drift_samples: VecDeque::new(),
            raw_drift_ms: 0.0,
            smoothed_drift_ms: 0.0,
            catching_drift_since: None,
            catching_clear_since: None,
            waiting_label_since: None,
            reconnect_since: None,
            ui_label: UiLabel::default(),
            ui_label_since: 0.0,
            last_state_reason: None,
            joining_group: None,
            join_attempts: 0,
            ui_open: false,
            next_groups_poll_at: f64::INFINITY,
            one_shot_ready_at: None,
            last_oneshot_ready_at: f64::NEG_INFINITY,
            last_correction: None,
            seek_count: 0,
            nudge_count: 0,
            dropped_dupes_stale: 0,
            retry_count: 0,
            buffering_reports: 0,
            buffering_suppressed: 0,
            local_rate: 1.0,
            verify_queue: Vec::new(),
        }
    }

    pub fn config(&self) -> &EngineConfig {
        &self.cfg
    }

    pub fn identity(&self) -> &Identity {
        &self.identity
    }

    pub fn set_identity_session(&mut self, session_id: Option<String>) {
        if let Some(id) = session_id {
            self.identity.session_id = Some(id);
        }
    }

    pub fn is_started(&self) -> bool {
        self.started
    }

    pub fn in_group(&self) -> bool {
        self.in_group
    }

    pub fn group_id(&self) -> Option<&str> {
        self.group.as_ref().map(|g| g.group_id.as_str())
    }

    pub fn clock(&self) -> &ClockSync {
        &self.clock
    }

    pub fn available_groups(&self) -> &[ProtoGroupInfo] {
        &self.groups
    }

    pub fn groups_loading(&self) -> bool {
        self.groups_loading
    }

    /// Drains one-shot events (remote action toasts, failures) for the host.
    pub fn drain_events(&mut self) -> Vec<WatchEvent> {
        self.events.drain(..).collect()
    }

    fn push_event(&mut self, event: WatchEvent) {
        if self.events.len() >= 64 {
            self.events.pop_front();
        }
        self.events.push_back(event);
    }

    /// Starts the background machinery: websocket, clock burst, session polling and heartbeat.
    pub fn start(&mut self, now: f64) -> Vec<Effect> {
        if self.started {
            return Vec::new();
        }
        self.now = now;
        self.started = true;
        self.error = None;
        self.groups_loaded = false;
        self.groups_loading = false;
        self.groups_first_request_at = None;
        self.confirmed_state = GroupState::Idle;
        self.events.clear();
        self.own_pause_until = 0.0;
        self.own_unpause_until = 0.0;
        self.remote_buffer_since = None;
        self.remote_buffer_notified = false;
        self.clock_burst = self.cfg.clock_burst_samples;
        self.next_clock_at = now;
        self.next_sessions_poll = now + 50.0;
        self.ui_label = UiLabel::default();
        self.ui_label_since = now;
        let mut fx = Vec::new();
        self.connect_ws(now, &mut fx);
        fx
    }

    pub fn set_ui_open(&mut self, open: bool) {
        self.ui_open = open;
        if open && !self.in_group {
            self.next_groups_poll_at = self.next_groups_poll_at.min(self.now);
        }
        if !open {
            self.next_groups_poll_at = f64::INFINITY;
        }
    }

    /// Any player command we emit taints the next few seconds of buffering as self-caused.
    fn finalize(&mut self, now: f64, fx: Vec<Effect>) -> Vec<Effect> {
        if fx.iter().any(|e| matches!(e, Effect::Player(c) if !matches!(c, PlayerCommand::Stop))) {
            self.self_caused_until = self.self_caused_until.max(now + self.cfg.self_cause_suppress_ms);
        }
        fx
    }

    /// Stops the engine. When in a group and `leave` is true, sends a best-effort Leave first.
    pub fn shutdown(&mut self, now: f64, leave: bool) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if leave && self.in_group {
            self.leaving = true;
            self.dispatch(&mut fx, HttpKind::LeaveGroup, Ack::Immediate);
        }
        self.started = false;
        self.ws_connected = false;
        self.ws_connecting = false;
        self.in_group = false;
        self.group = None;
        self.queue = None;
        self.anchor = None;
        self.pending = None;
        self.desired_group = None;
        self.peers.clear();
        self.inflight.clear();
        self.ack_waiters.clear();
        self.retries.clear();
        self.verify_queue.clear();
        self.one_shot_ready_at = None;
        self.joining_group = None;
        self.ui_label = UiLabel::default();
        self.drift_samples.clear();
        fx.push(Effect::WsClose);
        fx
    }

    fn connect_ws(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if self.ws_connected || self.ws_connecting {
            return;
        }
        self.ws_connecting = true;
        self.last_ws_event_at = now;
        fx.push(Effect::WsConnect);
    }

    fn schedule_reconnect(&mut self, now: f64) {
        let idx = (self.ws_attempt as usize).min(self.cfg.ws_backoff_ms.len().saturating_sub(1));
        let backoff = self.cfg.ws_backoff_ms.get(idx).copied().unwrap_or(5000.0);
        let jitter = (self.identity.device_id.bytes().fold(0u32, |a, b| a.wrapping_add(b as u32)) % 200) as f64;
        self.next_ws_at = now + backoff + jitter;
        self.ws_attempt = self.ws_attempt.saturating_add(1);
        self.ws_connecting = false;
    }

    pub fn on_ws_connected(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        self.ws_connected = true;
        self.ws_connecting = false;
        self.ws_attempt = 0;
        self.last_ws_event_at = now;
        let mut fx = Vec::new();
        self.clock_burst = self.cfg.clock_burst_samples;
        self.next_clock_at = now;
        self.next_sessions_poll = now;
        self.next_heartbeat = now;
        if self.in_group {
            // Re-sync via GET first; never blindly re-send Ready after a reconnect. Reset the
            // Ready generation so only a genuinely Waiting group reports readiness again.
            self.last_ready_generation = u64::MAX;
            self.reconnect_since = None;
            self.one_shot_ready_at = Some(now + 250.0);
            if let Some(gid) = self.group_id().map(str::to_string) {
                self.dispatch(&mut fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
            }
        }
        self.error = None;
        self.finalize(now, fx)
    }

    pub fn on_ws_disconnected(&mut self, now: f64, reason: Option<String>) -> Vec<Effect> {
        self.now = now;
        self.ws_connected = false;
        self.ws_connecting = false;
        self.last_ws_event_at = now;
        if let Some(r) = reason {
            if !r.is_empty() {
                self.record_error(format!("Connection lost: {r}"));
            }
        }
        let fx = Vec::new();
        if self.started {
            self.schedule_reconnect(now);
            if self.in_group && self.reconnect_since.is_none() {
                self.reconnect_since = Some(now);
            }
        }
        fx
    }

    pub fn on_ws_text(&mut self, now: f64, text: &str) -> Vec<Effect> {
        self.now = now;
        self.last_ws_event_at = now;
        let inbound = protocol::parse_ws_message(text);
        let mut fx = Vec::new();
        self.handle_inbound(now, inbound, &mut fx);
        self.finalize(now, fx)
    }

    fn handle_inbound(&mut self, now: f64, inbound: Inbound, fx: &mut Vec<Effect>) {
        match inbound {
            Inbound::Malformed(_) => {
                self.malformed = self.malformed.saturating_add(1);
            }
            Inbound::Command(cmd) => self.handle_command(now, cmd, fx),
            Inbound::GroupUpdate(update) => self.handle_group_update(now, update, fx),
            Inbound::PeerMessage { header, text } => {
                if header == WATCH_MESSAGE_HEADER {
                    self.handle_peer_message(now, &text);
                }
            }
            Inbound::KeepAlive | Inbound::Ignore { .. } => {}
        }
    }

    pub fn on_http(&mut self, now: f64, id: u64, outcome: HttpOutcome) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        let Some(inf) = self.inflight.remove(&id) else { return fx };
        let kind = inf.kind.clone();
        let status = outcome.status;
        match outcome.result.clone() {
            Ok(body) => {
                self.handle_http_ok(now, &kind, &inf, body, outcome, &mut fx);
            }
            Err(e) => {
                if self.is_verify_kind(&kind) && inf.attempts < self.cfg.max_retries {
                    // Never blindly re-send a state-changing request: ask the server for the
                    // authoritative group state first and only retry if the state proves the
                    // request was not applied.
                    self.verify_queue.push(Verify { kind: kind.clone(), ack: self.ack_for(&kind), attempts: inf.attempts, created_at: now });
                    if self.in_group {
                        if let Some(gid) = self.group_id().map(str::to_string) {
                            self.dispatch(&mut fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
                        }
                    } else if let Some(gid) = self.joining_group.clone().or_else(|| match &kind { HttpKind::JoinGroup { group_id } => Some(group_id.clone()), _ => None }) {
                        self.dispatch(&mut fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
                    }
                } else if self.should_retry(&kind) && inf.attempts < self.cfg.max_retries {
                    self.retry_count = self.retry_count.saturating_add(1);
                    let delay = 350.0 * (1u64 << (inf.attempts - 1).min(4)) as f64;
                    self.retries.push(Retry { at: now + delay, inflight: inf });
                } else {
                    self.handle_http_failure(&kind, &e, status, &mut fx);
                }
            }
        }
        self.finalize(now, fx)
    }

    fn is_verify_kind(&self, kind: &HttpKind) -> bool {
        matches!(
            kind,
            HttpKind::Pause | HttpKind::Unpause | HttpKind::Stop | HttpKind::Seek { .. }
                | HttpKind::SetNewQueue { .. } | HttpKind::SetPlaylistItem { .. }
                | HttpKind::NextItem { .. } | HttpKind::PreviousItem { .. }
                | HttpKind::Buffering { .. } | HttpKind::Ready { .. } | HttpKind::JoinGroup { .. }
        )
    }

    fn fail_join(&mut self, group_id: &str, note: &str) {
        if !group_id.is_empty() {
            self.groups.retain(|g| !eq_id(&g.group_id, group_id));
        }
        if self.joining_group.as_deref().is_some_and(|g| eq_id(g, group_id)) {
            self.joining_group = None;
        }
        if !self.in_group {
            self.detach_group();
        }
        self.push_event(WatchEvent::Failure(note.to_string()));
        self.next_groups_poll_at = self.now + 100.0;
    }

    fn record_error(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.error = Some(message.clone());
        self.push_event(WatchEvent::Failure(message));
    }

    fn remote_actor(&self) -> Option<String> {
        let others = self.other_participants();
        if others.len() == 1 { Some(others[0].clone()) } else { None }
    }

    fn self_buffering(&self) -> bool {
        self.buffering_reported || self.player.buffering
    }

    fn clear_remote_buffer(&mut self) {
        self.remote_buffer_since = None;
        if self.remote_buffer_notified {
            self.remote_buffer_notified = false;
            self.push_event(WatchEvent::BufferingEnded);
        }
    }

    fn note_remote_activity(&mut self, now: f64, prev_state: GroupState, state: GroupState, reason: &str) {
        let reason_pause = reason.eq_ignore_ascii_case("pause");
        let reason_unpause = reason.eq_ignore_ascii_case("unpause");
        let reason_buffer = reason.eq_ignore_ascii_case("buffer");
        let own_pause = reason_pause && now <= self.own_pause_until;
        if own_pause {
            self.own_pause_until = 0.0;
        }
        let own_unpause = reason_unpause && now <= self.own_unpause_until;
        if own_unpause {
            self.own_unpause_until = 0.0;
        }
        if reason_pause && !own_pause && prev_state == GroupState::Playing && state == GroupState::Paused {
            let who = self.remote_actor();
            self.push_event(WatchEvent::Paused { who });
        }
        if reason_unpause && !own_unpause && prev_state == GroupState::Paused && state == GroupState::Playing {
            let who = self.remote_actor();
            self.push_event(WatchEvent::Resumed { who });
        }
        if state == GroupState::Waiting && reason_buffer {
            if self.remote_buffer_since.is_none() && !self.self_buffering() {
                self.remote_buffer_since = Some(now);
                self.remote_buffer_notified = false;
            }
        } else {
            self.clear_remote_buffer();
        }
    }

    fn tick_remote_activity(&mut self, now: f64) {
        let Some(since) = self.remote_buffer_since else { return };
        if self.remote_buffer_notified || now - since < self.cfg.remote_buffer_toast_ms {
            return;
        }
        if self.self_buffering() || !self.in_group {
            self.remote_buffer_since = None;
            return;
        }
        self.remote_buffer_notified = true;
        let who = self.remote_actor();
        self.push_event(WatchEvent::Buffering { who });
    }

    fn handle_http_failure(&mut self, kind: &HttpKind, err: &str, status: Option<u16>, fx: &mut Vec<Effect>) {
        let _ = fx;
        match kind {
            HttpKind::GetGroup { .. } => {
                if status == Some(404) {
                    if let Some(gid) = self.joining_group.take() {
                        self.fail_join(&gid, "That party has ended.");
                    } else {
                        self.group_gone("That watch group has ended.");
                    }
                } else if let Some(gid) = self.joining_group.clone() {
                    self.fail_join(&gid, "That party has ended.");
                } else {
                    self.record_error(format!("Couldn't refresh the group: {err}"));
                }
            }
            HttpKind::UtcTime => {
                self.clock_in_flight = false;
                self.next_clock_at = self.now + 2_000.0;
            }
            HttpKind::GetSessions => {
                self.sessions_in_flight = false;
                self.next_sessions_poll = self.now + self.cfg.sessions_poll_ms;
            }
            HttpKind::ListGroups => {
                self.groups_loading = false;
                self.groups_first_request_at = None;
                // A failed background refresh keeps the last good list and says nothing; a
                // first-load failure is announced once, not on every retry.
                if !self.groups_loaded && !self.error.as_deref().is_some_and(|e| e.starts_with("Couldn't list watch groups")) {
                    self.record_error(format!("Couldn't list watch groups: {err}"));
                }
            }
            HttpKind::JoinGroup { group_id } => {
                let _ = err;
                let gid = group_id.clone();
                self.fail_join(&gid, "That party has ended.");
            }
            HttpKind::CreateGroup { .. } => {
                self.record_error(format!("Couldn't create the group: {err}"));
            }
            HttpKind::LeaveGroup => {
                self.pending_leave = false;
            }
            HttpKind::SendMessage { .. } => {}
            _ => {
                self.record_error(format!("Watch Together request failed: {err}"));
            }
        }
    }

    fn handle_http_ok(
        &mut self,
        now: f64,
        kind: &HttpKind,
        inf: &Inflight,
        body: Value,
        outcome: HttpOutcome,
        fx: &mut Vec<Effect>,
    ) {
        match kind {
            HttpKind::UtcTime => {
                self.clock_in_flight = false;
                if let Some(sample) = outcome.clock_sample {
                    self.clock.add(sample, now);
                }
                if self.clock_burst > 0 {
                    self.clock_burst -= 1;
                    self.next_clock_at = now + self.cfg.clock_burst_gap_ms;
                } else {
                    self.next_clock_at = now + self.cfg.clock_resync_ms;
                }
            }
            HttpKind::GetSessions => {
                self.sessions_in_flight = false;
                self.next_sessions_poll = now + self.cfg.sessions_poll_ms;
                self.apply_sessions(now, &protocol::parse_sessions(&body));
            }
            HttpKind::ListGroups => {
                self.groups_loading = false;
                self.groups_loaded = true;
                self.groups_first_request_at = None;
                self.groups = protocol::parse_groups(&body);
                if self.error.as_deref().is_some_and(|e| e.starts_with("Couldn't list watch groups")) {
                    self.error = None;
                }
            }
            HttpKind::GetGroup { .. } => {
                if let Some(info) = protocol::parse_group_info(&body) {
                    let gid = info.group_id.clone();
                    if self.joining_group.as_deref().is_some_and(|g| eq_id(g, &gid)) && !self.in_group {
                        // The party exists; the join response may just have been lost. Retrying
                        // Join is idempotent on Jellyfin (restores the session).
                        if let Some(v) = self.verify_queue.iter().find(|v| matches!(v.kind, HttpKind::JoinGroup { .. })).cloned() {
                            if v.attempts < self.cfg.max_retries {
                                self.retry_count = self.retry_count.saturating_add(1);
                                self.dispatch_attempt(fx, v.kind.clone(), Ack::Join(gid.clone()), v.attempts + 1);
                            }
                            self.verify_queue.retain(|x| !matches!(x.kind, HttpKind::JoinGroup { .. }));
                        }
                    }
                    self.reconcile_group_info(now, info);
                }
                self.resolve_verify(now, fx);
            }
            HttpKind::CreateGroup { .. } => {
                if let Some(info) = protocol::parse_group_info(&body) {
                    self.entered_group(now, info, fx);
                    if let Some(item) = self.player.item_id.clone() {
                        if self.player.loaded || self.player.position > 0.0 {
                            let ticks = secs_to_ticks(self.player.position);
                            self.dispatch(
                                fx,
                                HttpKind::SetNewQueue { queue: vec![item], position: 0, start_ticks: ticks },
                                Ack::Playback(PlaybackCommand::Unpause),
                            );
                        }
                    }
                } else {
                    self.record_error("The server returned an invalid group.");
                }
            }
            HttpKind::JoinGroup { .. } => {}
            HttpKind::LeaveGroup => {
                self.pending_leave = false;
                self.leaving = false;
            }
            HttpKind::Pause | HttpKind::Unpause | HttpKind::Stop | HttpKind::Seek { .. }
            | HttpKind::SetNewQueue { .. } | HttpKind::SetPlaylistItem { .. }
            | HttpKind::NextItem { .. } | HttpKind::PreviousItem { .. } | HttpKind::Buffering { .. }
            | HttpKind::Ready { .. } | HttpKind::Ping { .. } | HttpKind::SetIgnoreWait { .. }
            | HttpKind::SendMessage { .. } => {}
        }
        let ack = self.ack_for(kind);
        if ack != Ack::Immediate {
            self.ack_waiters.push(AckWaiter {
                kind: inf.kind.clone(),
                ack,
                attempts: inf.attempts,
                deadline: now + self.cfg.request_timeout_ms,
            });
        }
    }

    fn ack_for(&self, kind: &HttpKind) -> Ack {
        match kind {
            HttpKind::Pause => Ack::Playback(PlaybackCommand::Pause),
            HttpKind::Unpause => Ack::Playback(PlaybackCommand::Unpause),
            HttpKind::Stop => Ack::Playback(PlaybackCommand::Stop),
            HttpKind::Seek { .. } => Ack::Playback(PlaybackCommand::Seek),
            HttpKind::SetNewQueue { .. } => Ack::Playback(PlaybackCommand::Unpause),
            HttpKind::SetPlaylistItem { .. } | HttpKind::NextItem { .. } | HttpKind::PreviousItem { .. } => {
                Ack::Playback(PlaybackCommand::Seek)
            }
            HttpKind::JoinGroup { group_id } => Ack::Join(group_id.clone()),
            _ => Ack::Immediate,
        }
    }

    fn should_retry(&self, kind: &HttpKind) -> bool {
        // Only read-only requests are ever retried directly. State-changing requests go through
        // GET /SyncPlay/{id} first (see verify_queue).
        matches!(kind, HttpKind::GetGroup { .. })
    }

    fn resolve_verify(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if self.verify_queue.is_empty() {
            return;
        }
        let queue = std::mem::take(&mut self.verify_queue);
        for v in queue {
            if now - v.created_at > 15_000.0 || v.attempts >= self.cfg.max_retries {
                continue;
            }
            let retry = match &v.kind {
                HttpKind::JoinGroup { group_id } => !self.in_group && self.joining_group.as_deref().is_some_and(|g| eq_id(g, group_id)),
                HttpKind::Pause => self.group_state == GroupState::Playing,
                HttpKind::Unpause => self.group_state != GroupState::Playing && self.group_state != GroupState::Idle,
                HttpKind::Seek { .. } => self.group_state == GroupState::Playing,
                HttpKind::Stop => self.group_state != GroupState::Idle,
                HttpKind::Ready { .. } => self.group_state == GroupState::Waiting && self.player.loaded && !self.player.buffering,
                HttpKind::Buffering { .. } => self.group_state == GroupState::Playing && self.player.buffering,
                HttpKind::SetNewQueue { .. } => self.group_state == GroupState::Idle,
                HttpKind::NextItem { .. } | HttpKind::PreviousItem { .. } | HttpKind::SetPlaylistItem { .. } => self.group_state == GroupState::Playing || self.group_state == GroupState::Paused,
                _ => false,
            };
            if retry {
                self.retry_count = self.retry_count.saturating_add(1);
                let ack = self.ack_for(&v.kind);
                self.dispatch_attempt(fx, v.kind.clone(), ack, v.attempts + 1);
            }
        }
    }

    fn dispatch(&mut self, fx: &mut Vec<Effect>, kind: HttpKind, ack: Ack) {
        self.dispatch_attempt(fx, kind, ack, 1);
    }

    fn dispatch_attempt(&mut self, fx: &mut Vec<Effect>, kind: HttpKind, _ack: Ack, attempts: u32) {
        let id = self.next_req_id;
        self.next_req_id += 1;
        let request = build_request(id, &kind);
        let inf = Inflight {
            kind,
            attempts,
            deadline: self.now + self.cfg.http_deadline_ms,
        };
        self.inflight.insert(id, inf);
        fx.push(Effect::Http(request));
    }

    fn dispatch_fire_and_forget(&mut self, fx: &mut Vec<Effect>, kind: HttpKind) {
        let id = self.next_req_id;
        self.next_req_id += 1;
        fx.push(Effect::Http(build_request(id, &kind)));
    }

    fn apply_sessions(&mut self, now: f64, sessions: &[SessionInfo]) {
        self.dir.clear();
        self.sessions_all.clear();
        for s in sessions {
            if !s.device_id.is_empty() && eq_id(&s.device_id, &self.identity.device_id) {
                self.own_session_id = Some(s.id.clone());
                self.identity.session_id.get_or_insert_with(|| s.id.clone());
                self.own_image_tag = s.image_tag.clone();
                continue;
            }
            if let Some(id) = &self.identity.session_id {
                if eq_id(id, &s.id) {
                    self.own_session_id = Some(s.id.clone());
                    self.own_image_tag = s.image_tag.clone();
                    continue;
                }
            }
            let is_splice = s.client.to_ascii_lowercase().contains("splice");
            if Some(&s.id) != self.own_session_id.as_ref() {
                let key = if s.device_id.is_empty() { s.id.clone() } else { s.device_id.clone() };
                let entry = DirSession {
                    session_id: s.id.clone(),
                    device_id: s.device_id.clone(),
                    user_id: s.user_id.clone(),
                    user_name: s.user_name.clone(),
                    image_tag: s.image_tag.clone(),
                    seen_at: now,
                    item_id: s.item_id.clone(),
                    item_title: s.item_title.clone(),
                    item_kind: s.item_kind.clone(),
                    series_name: s.series_name.clone(),
                    season: s.season,
                    episode: s.episode,
                    paused: s.paused.unwrap_or(false),
                };
                self.sessions_all.insert(key.clone(), entry.clone());
                if is_splice {
                    self.dir.insert(key, entry);
                }
            }
        }
    }

    // ── User actions ────────────────────────────────────────────────────────────────────

    pub fn user_create_group(&mut self, now: f64, name: &str) -> Vec<Effect> {
        self.now = now;
        if !self.started {
            return Vec::new();
        }
        self.error = None;
        self.leaving = false;
        self.own_pause_until = 0.0;
        self.own_unpause_until = 0.0;
        self.joining_group = None;
        let name = name.trim();
        let name = if name.is_empty() { format!("{}'s watch party", self.identity.user_name) } else { name.to_string() };
        let mut fx = Vec::new();
        self.dispatch(&mut fx, HttpKind::CreateGroup { name }, Ack::Immediate);
        self.finalize(now, fx)
    }

    pub fn user_join_group(&mut self, now: f64, group_id: &str) -> Vec<Effect> {
        self.now = now;
        if !self.started || group_id.trim().is_empty() {
            return Vec::new();
        }
        self.error = None;
        self.own_pause_until = 0.0;
        self.own_unpause_until = 0.0;
        self.leaving = false;
        self.joining_group = Some(group_id.to_string());
        self.desired_group = Some(group_id.to_string());
        self.join_attempts = 0;
        let mut fx = Vec::new();
        self.dispatch(&mut fx, HttpKind::JoinGroup { group_id: group_id.to_string() }, Ack::Join(group_id.to_string()));
        self.finalize(now, fx)
    }

    pub fn user_leave_group(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        let was_group = self.group_id().map(str::to_string);
        let was_in_group = self.in_group;
        if !self.in_group && self.desired_group.is_none() && self.joining_group.is_none() {
            return fx;
        }
        self.leaving = true;
        self.desired_group = None;
        self.joining_group = None;
        self.verify_queue.retain(|v| !matches!(v.kind, HttpKind::JoinGroup { .. } | HttpKind::Ready { .. }));
        self.inflight.retain(|_, inf| !matches!(inf.kind, HttpKind::JoinGroup { .. }));
        self.ack_waiters.retain(|w| !matches!(w.kind, HttpKind::JoinGroup { .. }));
        if self.started {
            self.dispatch(&mut fx, HttpKind::LeaveGroup, Ack::Immediate);
        }
        if let Some(gid) = &was_group {
            self.groups.retain(|g| !eq_id(&g.group_id, gid));
        }
        self.detach_group();
        // Leaving keeps local playback going: only undo a drift rate nudge.
        if was_in_group {
            self.local_rate = 1.0;
            fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
        }
        self.next_groups_poll_at = self.now + 100.0;
        self.finalize(now, fx)
    }

    pub fn user_pause(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if !self.in_group || !self.started {
            return fx;
        }
        self.pause_requested_until = now + self.cfg.request_timeout_ms + 300.0;
        self.own_pause_until = self.pause_requested_until;
        if !self.player.paused {
            fx.push(Effect::Player(PlayerCommand::Pause));
        }
        self.dispatch(&mut fx, HttpKind::Pause, Ack::Playback(PlaybackCommand::Pause));
        self.finalize(now, fx)
    }

    pub fn user_unpause(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if !self.in_group || !self.started {
            return fx;
        }
        self.pause_requested_until = 0.0;
        self.own_unpause_until = now + self.cfg.request_timeout_ms + 300.0;
        self.dispatch(&mut fx, HttpKind::Unpause, Ack::Playback(PlaybackCommand::Unpause));
        self.finalize(now, fx)
    }

    pub fn user_seek(&mut self, now: f64, position_secs: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if !self.in_group || !self.started {
            return fx;
        }
        let ticks = secs_to_ticks(position_secs.max(0.0));
        self.dispatch(&mut fx, HttpKind::Seek { ticks }, Ack::Playback(PlaybackCommand::Seek));
        self.finalize(now, fx)
    }

    pub fn user_next(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if !self.in_group || !self.started {
            return fx;
        }
        if let Some(p) = self.current_playlist_id() {
            self.dispatch(&mut fx, HttpKind::NextItem { playlist_item_id: p }, Ack::Playback(PlaybackCommand::Seek));
        }
        self.finalize(now, fx)
    }

    pub fn user_previous(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if !self.in_group || !self.started {
            return fx;
        }
        if let Some(p) = self.current_playlist_id() {
            self.dispatch(&mut fx, HttpKind::PreviousItem { playlist_item_id: p }, Ack::Playback(PlaybackCommand::Seek));
        }
        self.finalize(now, fx)
    }

    pub fn user_request_groups(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        if !self.started || self.groups_loading {
            return Vec::new();
        }
        self.groups_loading = true;
        if !self.groups_loaded { self.groups_first_request_at = Some(now); }
        self.next_groups_poll_at = now + self.cfg.groups_poll_ms;
        let mut fx = Vec::new();
        self.dispatch(&mut fx, HttpKind::ListGroups, Ack::Immediate);
        fx
    }

    /// Manual "Resync now": force a hard seek to the group timeline, refresh the clock and group
    /// membership, and ask the server for an authoritative current-state command if needed.
    pub fn user_resync(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        let mut fx = Vec::new();
        if !self.started {
            return fx;
        }
        self.drift.reset_rate();
        self.drift.over_seek_since = None;
        self.drift_samples.clear();
        self.last_drift_ms = 0.0;
        self.raw_drift_ms = 0.0;
        self.smoothed_drift_ms = 0.0;
        self.drift.suppress_until = now + 300.0;
        self.catching_drift_since = None;
        self.catching_clear_since = None;
        self.clock_burst = self.cfg.clock_burst_samples;
        self.next_clock_at = now;
        self.next_sessions_poll = now;
        self.next_heartbeat = now;
        self.next_groups_poll_at = now;
        if !self.ws_connected {
            self.ws_connecting = false;
            self.next_ws_at = now;
            self.connect_ws(now, &mut fx);
        }
        if self.in_group {
            if let Some(gid) = self.group_id().map(str::to_string) {
                self.dispatch(&mut fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
            }
            if let Some(target) = self.expected_position(now) {
                if self.player.loaded && self.current_item_matches() {
                    if !self.player.paused {
                        fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
                    }
                    fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                    self.drift.suppress_until = now + self.cfg.seek_cooldown_ms;
                    self.seek_count = self.seek_count.saturating_add(1);
                    self.last_correction = Some(("manual seek".into(), (target - self.player.position) * 1000.0, now));
                }
            }
            if self.group_state == GroupState::Waiting {
                self.last_ready_generation = u64::MAX;
            }
        }
        self.finalize(now, fx)
    }

    pub fn user_reported_ended(&mut self, now: f64) -> Vec<Effect> {
        self.now = now;
        if !self.in_group {
            return Vec::new();
        }
        self.user_next(now)
    }

    // ── Group updates & commands ─────────────────────────────────────────────────────────

    fn entered_group(&mut self, now: f64, info: ProtoGroupInfo, fx: &mut Vec<Effect>) {
        let _ = fx;
        let new_group = self.group.as_ref().is_none_or(|g| !eq_id(&g.group_id, &info.group_id));
        self.in_group = true;
        self.leaving = false;
        self.desired_group = Some(info.group_id.clone());
        self.group_state = info.state;
        self.confirmed_state = info.state;
        self.own_pause_until = 0.0;
        self.own_unpause_until = 0.0;
        self.remote_buffer_since = None;
        self.remote_buffer_notified = false;
        self.group_state_since = now;
        if new_group {
            self.queue = None;
            self.anchor = None;
            self.pending = None;
            self.seen_keys.clear();
            self.last_cmd = None;
            self.max_emitted = None;
            self.peers.clear();
            self.drift = DriftState { rate: 1.0, ..DriftState::default() };
            self.drift_samples.clear();
            self.last_ready_generation = u64::MAX;
            self.last_drift_ms = 0.0;
            self.raw_drift_ms = 0.0;
            self.smoothed_drift_ms = 0.0;
            self.catching_drift_since = None;
            self.catching_clear_since = None;
        }
        if self.joining_group.as_deref().is_some_and(|g| eq_id(g, &info.group_id)) {
            self.joining_group = None;
        }
        self.join_attempts = 0;
        self.group = Some(info);
        self.last_server_update = now;
        self.last_state_reason = None;
        self.ready_generation = self.ready_generation.wrapping_add(1);
        self.last_ready_generation = u64::MAX;
        self.watchdog_attempts = 0;
        self.next_heartbeat = now;
        self.next_sessions_poll = now;
        self.group_refresh_at = Some(now + 200.0);
        self.ui_label = UiLabel::watching_with(&self.participants_vec(), &self.identity.user_name);
        self.ui_label_since = now;
        self.waiting_label_since = None;
        self.catching_drift_since = None;
        self.error = None;
        let _ = fx;
    }

    fn detach_group(&mut self) {
        self.clear_remote_buffer();
        self.in_group = false;
        self.group = None;
        self.queue = None;
        self.anchor = None;
        self.pending = None;
        self.buffering_reported = false;
        self.buffering_since = None;
        self.buffering_episode_counted = false;
        self.ignore_wait = false;
        self.drift = DriftState { rate: 1.0, ..DriftState::default() };
        self.drift_samples.clear();
        self.last_drift_ms = 0.0;
        self.raw_drift_ms = 0.0;
        self.smoothed_drift_ms = 0.0;
        self.catching_drift_since = None;
        self.catching_clear_since = None;
        self.waiting_label_since = None;
        self.reconnect_since = None;
        self.peers.clear();
        self.desired_group = None;
        self.joining_group = None;
        self.last_cmd = None;
        self.last_state_reason = None;
        self.seen_keys.clear();
        self.max_emitted = None;
        self.group_state = GroupState::Idle;
        self.confirmed_state = GroupState::Idle;
        self.own_pause_until = 0.0;
        self.own_unpause_until = 0.0;
        self.watchdog_attempts = 0;
        self.one_shot_ready_at = None;
        self.ui_label = UiLabel::default();
        self.ui_label_since = self.now;
        self.verify_queue.clear();
    }

    fn participants_vec(&self) -> Vec<String> {
        self.group.as_ref().map(|g| g.participants.clone()).unwrap_or_default()
    }

    fn group_gone(&mut self, why: &str) {
        self.detach_group();
        self.push_event(WatchEvent::Failure(why.to_string()));
    }

    fn reconcile_group_info(&mut self, now: f64, info: ProtoGroupInfo) {
        if !self.in_group {
            return;
        }
        let changed_state = info.state != self.group_state;
        self.confirmed_state = info.state;
        self.last_server_update = now;
        self.group = Some(info.clone());
        if changed_state {
            self.group_state = info.state;
            self.group_state_since = now;
            self.ready_generation = self.ready_generation.wrapping_add(1);
            if info.state == GroupState::Waiting {
                // A fresh Waiting episode needs exactly one readiness report once we are ready.
                self.last_ready_generation = u64::MAX;
            } else if matches!(info.state, GroupState::Playing | GroupState::Paused) {
                self.last_state_reason = None;
                if now - self.last_oneshot_ready_at >= 10_000.0 {
                    self.one_shot_ready_at = Some(now + 200.0);
                }
            }
        }
    }

    fn handle_group_update(&mut self, now: f64, update: GroupUpdate, fx: &mut Vec<Effect>) {
        match update {
            GroupUpdate::NotInGroup => {
                if self.leaving {
                    return;
                }
                if let Some(gid) = self.joining_group.clone() {
                    self.fail_join(&gid, "That party has ended.");
                    return;
                }
                if let Some(gid) = self.desired_group.clone() {
                    if self.in_group && self.join_attempts < 2 {
                        self.join_attempts += 1;
                        self.dispatch(fx, HttpKind::JoinGroup { group_id: gid.clone() }, Ack::Join(gid));
                    }
                }
            }
            GroupUpdate::GroupDoesNotExist => {
                if let Some(gid) = self.joining_group.clone() {
                    self.fail_join(&gid, "That party has ended.");
                } else if let Some(gid) = self.group_id().map(str::to_string) {
                    self.groups.retain(|g| !eq_id(&g.group_id, &gid));
                    self.detach_group();
                    self.push_event(WatchEvent::Failure("That party has ended.".into()));
                    self.next_groups_poll_at = now + 100.0;
                } else {
                    self.push_event(WatchEvent::Failure("That party has ended.".into()));
                    self.next_groups_poll_at = now + 100.0;
                }
            }
            GroupUpdate::LibraryAccessDenied | GroupUpdate::JoinGroupDenied => {
                if let Some(gid) = self.joining_group.clone() {
                    self.fail_join(&gid, "That party has ended.");
                } else if let Some(gid) = self.group_id().map(str::to_string) {
                    self.groups.retain(|g| !eq_id(&g.group_id, &gid));
                    self.detach_group();
                    self.push_event(WatchEvent::Failure("That party has ended.".into()));
                    self.next_groups_poll_at = now + 100.0;
                } else {
                    self.push_event(WatchEvent::Failure("That party has ended.".into()));
                }
            }
            GroupUpdate::GroupLeft { group_id } => {
                if self.group.as_ref().is_some_and(|g| eq_id(&g.group_id, &group_id)) || self.in_group {
                    if let Some(gid) = &self.group {
                        self.groups.retain(|g| !eq_id(&g.group_id, &gid.group_id));
                    }
                    self.detach_group();
                    if !self.leaving {
                        self.push_event(WatchEvent::Failure("That party has ended.".into()));
                    }
                    self.leaving = false;
                    self.next_groups_poll_at = now + 100.0;
                }
            }
            GroupUpdate::GroupJoined { group_id: _, info } => {
                if self.leaving && self.desired_group.is_none() {
                    return;
                }
                self.mark_acked_join(&info.group_id);
                self.verify_queue.retain(|v| !matches!(v.kind, HttpKind::JoinGroup { .. }));
                self.entered_group(now, info, fx);
                self.error = None;
            }
            GroupUpdate::UserJoined { group_id, user } => {
                if !self.group_matches(&group_id) {
                    return;
                }
                self.last_server_update = now;
                if !user.is_empty() && let Some(g) = self.group.as_mut() {
                    if !g.participants.iter().any(|p| p.eq_ignore_ascii_case(&user)) {
                        g.participants.push(user);
                    }
                }
                self.group_refresh_at = Some(now + 250.0);
                if self.ui_open {
                    self.next_groups_poll_at = self.next_groups_poll_at.min(now + 150.0);
                }
            }
            GroupUpdate::UserLeft { group_id, user } => {
                if !self.group_matches(&group_id) {
                    return;
                }
                self.last_server_update = now;
                if let Some(g) = self.group.as_mut() {
                    if !user.is_empty() {
                        g.participants.retain(|p| !p.eq_ignore_ascii_case(&user));
                    }
                }
                self.group_refresh_at = Some(now + 250.0);
                if self.ui_open {
                    self.next_groups_poll_at = self.next_groups_poll_at.min(now + 150.0);
                }
            }
            GroupUpdate::StateUpdate { group_id, state, reason } => {
                if !self.group_matches(&group_id) {
                    return;
                }
                self.mark_acked_state(state, reason.as_deref());
                self.last_server_update = now;
                self.last_state_reason = reason.clone();
                if state != self.group_state {
                    self.group_state_since = now;
                    self.ready_generation = self.ready_generation.wrapping_add(1);
                }
                if state == GroupState::Waiting {
                    // A Waiting episode expects one readiness report from each client.
                    self.last_ready_generation = u64::MAX;
                }
                let prev_confirmed = self.confirmed_state;
                self.note_remote_activity(now, prev_confirmed, state, reason.as_deref().unwrap_or(""));
                self.confirmed_state = state;
                self.group_state = state;
                if let Some(g) = self.group.as_mut() {
                    g.state = state;
                }
                self.reconcile_state(now, state, fx);
            }
            GroupUpdate::PlayQueue { group_id, queue } => {
                if !self.group_matches(&group_id) {
                    return;
                }
                self.last_server_update = now;
                self.mark_acked_queue();
                self.ready_generation = self.ready_generation.wrapping_add(1);
                // Joining or changing the queue puts Jellyfin into Waiting before any StateUpdate
                // arrives; the queue update itself (IsPlaying=false, NewPlaylist/SetCurrentItem)
                // is the signal that we now need to report Ready.
                let queue_enters_wait = !queue.is_playing
                    && self.group_state != GroupState::Waiting
                    && matches!(queue.reason.as_str(), "NewPlaylist" | "SetCurrentItem" | "NextItem" | "PreviousItem");
                if queue_enters_wait {
                    self.group_state = GroupState::Waiting;
                    self.group_state_since = now;
                    self.last_state_reason = Some(queue.reason.clone());
                    self.last_ready_generation = u64::MAX;
                }
                let playing_changed = !same_id(
                    self.queue.as_ref().and_then(|q| q.playing_item()).map(|i| i.playlist_item_id.as_str()),
                    queue.playing_item().map(|i| i.playlist_item_id.as_str()),
                );
                self.queue = Some(queue.clone());
                if playing_changed {
                    self.pending = None;
                    self.anchor = None;
                    self.last_cmd = None;
                    self.max_emitted = None;
                    self.seen_keys.clear();
                    self.drift_samples.clear();
                    self.catching_drift_since = None;
                    self.ready_generation = self.ready_generation.wrapping_add(1);
                    self.last_ready_generation = u64::MAX;
                }
                if self.ui_open {
                    self.next_groups_poll_at = self.next_groups_poll_at.min(now + 150.0);
                }
                if let Some(item) = queue.playing_item().cloned() {
                    let pos = ticks_to_secs(queue.start_position_ticks);
                    let should_play = queue.is_playing && self.group_state == GroupState::Playing;
                    if !self.player.has_item(&item.item_id) {
                        self.load_item(now, &item.item_id, pos, !should_play, fx);
                    }
                    if self.anchor.as_ref().is_none_or(|a| !eq_id(&a.item_id, &item.item_id)) {
                        self.anchor = Some(Anchor {
                            item_id: item.item_id.clone(),
                            playlist_item_id: item.playlist_item_id.clone(),
                            when_ms: self.clock.to_server_ms(now),
                            position_ticks: queue.start_position_ticks,
                            playing: should_play,
                            set_at: now,
                        });
                    }
                    if !should_play && self.player.has_item(&item.item_id) {
                        let target = ticks_to_secs(queue.start_position_ticks);
                        if !self.player.paused || (self.player.position - target).abs() > 0.35 {
                            if !self.player.paused {
                                fx.push(Effect::Player(PlayerCommand::Pause));
                            }
                            fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                            self.drift.suppress_until = now + 400.0;
                        }
                    }
                } else if queue.playlist.is_empty() && self.group_state == GroupState::Idle {
                    self.anchor = None;
                }
            }
        }
    }

    fn group_matches(&self, group_id: &str) -> bool {
        if !self.in_group {
            return false;
        }
        if group_id.is_empty() {
            return true;
        }
        self.group.as_ref().is_some_and(|g| eq_id(&g.group_id, group_id))
            || self.desired_group.as_deref().is_some_and(|g| eq_id(g, group_id))
    }

    fn load_item(&mut self, now: f64, item_id: &str, position: f64, paused: bool, fx: &mut Vec<Effect>) {
        if self.last_load_item.as_deref().is_some_and(|i| eq_id(i, item_id))
            && now - self.last_load_request_at < 1_500.0
        {
            return;
        }
        self.last_load_item = Some(item_id.to_string());
        self.last_load_request_at = now;
        self.drift.suppress_until = now + 1_000.0;
        fx.push(Effect::Player(PlayerCommand::Load { item_id: item_id.to_string(), position: position.max(0.0), paused }));
    }

    fn reconcile_state(&mut self, now: f64, state: GroupState, fx: &mut Vec<Effect>) {
        let scheduled_future = self.pending.as_ref().is_some_and(|p| p.execute_at_local > now);
        match state {
            GroupState::Idle => {}
            GroupState::Waiting => {
                // Pause at the group position; tick_waiting reports Ready exactly once per
                // Waiting episode after the decoder has settled.
                if !scheduled_future {
                    if let Some(target) = self.expected_position(now) {
                        if self.current_item_matches() && self.player.loaded && !self.player.buffering {
                            if !self.player.paused {
                                fx.push(Effect::Player(PlayerCommand::Pause));
                            }
                            if (self.player.position - target).abs() > 0.35 {
                                fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                            }
                            self.drift.suppress_until = now + 250.0;
                        }
                    }
                }
            }
            GroupState::Paused => {
                if !scheduled_future && self.current_item_matches() && self.player.loaded {
                    if !self.player.paused {
                        fx.push(Effect::Player(PlayerCommand::Pause));
                    }
                    if let Some(target) = self.expected_position(now) {
                        if (self.player.position - target).abs() > 0.35 {
                            fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                        }
                    }
                    // One throttled GET+Ready resync (never a periodic loop) if we have no
                    // authoritative anchor from a server command yet.
                    if self.last_cmd.as_ref().is_none_or(|(_, c)| c.command != PlaybackCommand::Pause)
                        && now - self.last_oneshot_ready_at >= 10_000.0
                    {
                        self.one_shot_ready_at.get_or_insert(now + 300.0);
                    }
                }
            }
            GroupState::Playing => {
                if !scheduled_future && self.current_item_matches() {
                    let have_anchor = self.anchor.as_ref().is_some_and(|a| {
                        a.playing && self.player.item_id.as_deref().is_some_and(|i| eq_id(&a.item_id, i))
                    });
                    if self.player.paused && self.player.loaded && !self.player.buffering && self.pause_requested_until < now {
                        self.drift.paused_since = Some(now);
                    }
                    if !have_anchor && now - self.last_oneshot_ready_at >= 10_000.0 {
                        // Ask once for the current server timeline (PlayingGroupState.Ready
                        // re-sends the current Unpause to this session only, no group bounce).
                        self.one_shot_ready_at.get_or_insert(now + 300.0);
                    }
                }
            }
        }
    }

    fn handle_command(&mut self, now: f64, cmd: SendCommand, fx: &mut Vec<Effect>) {
        if !self.in_group {
            return;
        }
        if let Some(g) = self.group.as_ref() {
            if !cmd.group_id.is_empty() && !eq_id(&g.group_id, &cmd.group_id) {
                return;
            }
        }
        let key = CmdKey::from(&cmd);
        self.mark_acked_command(cmd.command);

        if self.seen_keys.iter().any(|k| *k == key) {
            if let Some(p) = &self.pending {
                if p.key == key {
                    return;
                }
            }
            self.dropped_dupes_stale = self.dropped_dupes_stale.saturating_add(1);
            self.reconcile_duplicate(now, &cmd, fx);
            return;
        }
        if let Some(max) = self.max_emitted {
            if (key.emitted_at_ms as f64) + 80.0 < max {
                self.dropped_dupes_stale = self.dropped_dupes_stale.saturating_add(1);
                return;
            }
        }
        let emitted = key.emitted_at_ms as f64;
        self.max_emitted = Some(self.max_emitted.map_or(emitted, |m| m.max(emitted)));
        self.seen_keys.push_back(key.clone());
        while self.seen_keys.len() > 96 {
            self.seen_keys.pop_front();
        }
        self.pending = None;
        let target_item = self.resolve_item_for_playlist(&cmd.playlist_item_id);
        let execute_at_local = self.clock.to_local_ms(cmd.when_ms);
        if let Some(item_id) = target_item.clone() {
            if !self.player.has_item(&item_id) {
                let start_paused = !(cmd.command == PlaybackCommand::Unpause && execute_at_local <= now + 50.0);
                self.load_item(now, &item_id, ticks_to_secs(cmd.position_ticks), start_paused, fx);
            }
        }
        self.last_cmd = Some((key.clone(), cmd.clone()));
        self.pending = Some(PendingCommand { key, cmd, item_id: target_item, execute_at_local });
    }

    fn reconcile_duplicate(&mut self, now: f64, cmd: &SendCommand, fx: &mut Vec<Effect>) {
        match cmd.command {
            PlaybackCommand::Unpause => {
                if self.group_state == GroupState::Playing && self.player.paused && !self.player.buffering && self.pause_requested_until < now {
                    fx.push(Effect::Player(PlayerCommand::Play));
                    if let Some(target) = self.expected_position(now) {
                        if (self.player.position - target).abs() > 0.3 {
                            fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                        }
                    }
                }
            }
            PlaybackCommand::Pause => {
                let target = ticks_to_secs(cmd.position_ticks);
                if !self.player.paused {
                    fx.push(Effect::Player(PlayerCommand::Pause));
                }
                if (self.player.position - target).abs() > 0.3 {
                    fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                }
                self.drift.suppress_until = now + 500.0;
            }
            PlaybackCommand::Seek => {
                let target = ticks_to_secs(cmd.position_ticks);
                if !self.player.paused {
                    fx.push(Effect::Player(PlayerCommand::Pause));
                }
                if (self.player.position - target).abs() > 0.25 {
                    fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                }
                self.drift.suppress_until = now + 600.0;
            }
            PlaybackCommand::Stop => {
                if self.player.item_id.is_some() {
                    fx.push(Effect::Player(PlayerCommand::Stop));
                }
            }
        }
    }

    fn resolve_item_for_playlist(&self, playlist_item_id: &str) -> Option<String> {
        if let Some(q) = &self.queue {
            if !playlist_item_id.is_empty() {
                if let Some(item) = q.playlist.iter().find(|i| eq_id(&i.playlist_item_id, playlist_item_id)) {
                    return Some(item.item_id.clone());
                }
            }
            if let Some(item) = q.playing_item() {
                return Some(item.item_id.clone());
            }
        }
        self.player.item_id.clone()
    }

    fn current_playlist_id(&self) -> Option<String> {
        self.queue.as_ref().and_then(|q| q.playing_item()).map(|i| i.playlist_item_id.clone())
            .or_else(|| self.anchor.as_ref().map(|a| a.playlist_item_id.clone()).filter(|p| !p.is_empty()))
            .or_else(|| self.pending.as_ref().map(|p| p.cmd.playlist_item_id.clone()).filter(|p| !p.is_empty()))
    }

    fn current_item_matches(&self) -> bool {
        match (self.player.item_id.as_deref(), self.queue.as_ref().and_then(|q| q.playing_item())) {
            (Some(p), Some(i)) => eq_id(p, &i.item_id),
            (Some(_), None) => self.anchor.as_ref().is_some_and(|a| self.player.has_item(&a.item_id)),
            _ => false,
        }
    }

    fn current_item_id(&self) -> Option<String> {
        self.queue.as_ref().and_then(|q| q.playing_item()).map(|i| i.item_id.clone())
            .or_else(|| self.anchor.as_ref().map(|a| a.item_id.clone()))
            .or_else(|| self.pending.as_ref().and_then(|p| p.item_id.clone()))
    }

    fn expected_position(&self, now: f64) -> Option<f64> {
        let server_now = self.clock.to_server_ms(now);
        if let Some(a) = &self.anchor {
            let queue_item = self.queue.as_ref().and_then(|q| q.playing_item());
            if queue_item.is_none() || queue_item.is_some_and(|i| eq_id(&i.item_id, &a.item_id)) {
                let base = ticks_to_secs(a.position_ticks);
                let pos = if a.playing {
                    base + ((server_now - a.when_ms).max(0.0) / 1000.0)
                } else {
                    base
                };
                return Some(self.clamp_pos(pos));
            }
        }
        if let Some(q) = &self.queue {
            let base = ticks_to_secs(q.start_position_ticks);
            let pos = if q.is_playing && self.group_state == GroupState::Playing {
                base + ((server_now - self.last_server_update).max(0.0) / 1000.0)
            } else {
                base
            };
            return Some(self.clamp_pos(pos));
        }
        None
    }

    fn clamp_pos(&self, pos: f64) -> f64 {
        if self.player.duration > 1.0 { pos.clamp(0.0, self.player.duration) } else { pos.max(0.0) }
    }

    fn apply_due(&mut self, now: f64, fx: &mut Vec<Effect>) {
        let due = self.pending.as_ref().is_some_and(|p| p.execute_at_local <= now);
        if !due {
            return;
        }
        let Some(p) = self.pending.take() else { return };
        self.apply_command(now, p, fx);
    }

    fn apply_command(&mut self, now: f64, p: PendingCommand, fx: &mut Vec<Effect>) {
        let cmd = p.cmd;
        let server_now = self.clock.to_server_ms(now);
        let item = p
            .item_id
            .clone()
            .or_else(|| self.resolve_item_for_playlist(&cmd.playlist_item_id))
            .or_else(|| self.current_item_id());
        match cmd.command {
            PlaybackCommand::Unpause => {
                let Some(item) = item else {
                    self.record_error("The group started an item Splice doesn't know.");
                    return;
                };
                let late = (server_now - cmd.when_ms).max(0.0) / 1000.0;
                let target = self.clamp_pos(ticks_to_secs(cmd.position_ticks) + late);
                if !self.player.has_item(&item) || !self.player.loaded {
                    self.load_item(now, &item, target, false, fx);
                } else {
                    if self.player.paused {
                        fx.push(Effect::Player(PlayerCommand::Play));
                    }
                    if (self.player.position - target).abs() > 0.25 {
                        fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                        self.drift.suppress_until = now + self.cfg.seek_cooldown_ms * 0.6;
                        self.drift.last_seek_at = now;
                    }
                }
                if self.drift.rate != 1.0 || self.player.rate != 1.0 {
                    fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
                }
                self.drift.reset_rate();
                self.drift.over_seek_since = None;
                self.drift_samples.clear();
                self.raw_drift_ms = 0.0;
                self.smoothed_drift_ms = 0.0;
                self.catching_drift_since = None;
                self.drift.paused_since = None;
                self.local_rate = 1.0;
                self.anchor = Some(Anchor {
                    item_id: item,
                    playlist_item_id: cmd.playlist_item_id.clone(),
                    when_ms: cmd.when_ms,
                    position_ticks: cmd.position_ticks,
                    playing: true,
                    set_at: now,
                });
                if self.group_state != GroupState::Playing {
                    self.group_state = GroupState::Playing;
                    self.group_state_since = now;
                }
                if let Some(g) = self.group.as_mut() {
                    g.state = GroupState::Playing;
                }
                self.pause_requested_until = 0.0;
                self.watchdog_attempts = 0;
                self.last_cmd_apply_at = now;
            }
            PlaybackCommand::Pause => {
                let target = self.clamp_pos(ticks_to_secs(cmd.position_ticks));
                if item.as_deref().is_some_and(|i| !self.player.has_item(i)) || !self.player.loaded {
                    if let Some(item) = item.as_deref() {
                        self.load_item(now, item, target, true, fx);
                    }
                } else {
                    if !self.player.paused {
                        fx.push(Effect::Player(PlayerCommand::Pause));
                    }
                    if (self.player.position - target).abs() > 0.15 {
                        fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                        self.drift.last_seek_at = now;
                    }
                }
                if self.drift.rate != 1.0 || self.player.rate != 1.0 {
                    fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
                }
                self.drift.reset_rate();
                self.drift_samples.clear();
                self.raw_drift_ms = 0.0;
                self.smoothed_drift_ms = 0.0;
                self.local_rate = 1.0;
                if let Some(item) = item {
                    self.anchor = Some(Anchor {
                        item_id: item,
                        playlist_item_id: cmd.playlist_item_id.clone(),
                        when_ms: cmd.when_ms,
                        position_ticks: cmd.position_ticks,
                        playing: false,
                        set_at: now,
                    });
                }
                if self.group_state == GroupState::Playing {
                    self.group_state = GroupState::Paused;
                    self.group_state_since = now;
                }
                self.drift.suppress_until = now + 350.0;
                self.last_cmd_apply_at = now;
            }
            PlaybackCommand::Seek => {
                let target = self.clamp_pos(ticks_to_secs(cmd.position_ticks));
                if item.as_deref().is_some_and(|i| !self.player.has_item(i)) || !self.player.loaded {
                    if let Some(item) = item.as_deref() {
                        self.load_item(now, item, target, true, fx);
                    }
                } else {
                    if !self.player.paused {
                        fx.push(Effect::Player(PlayerCommand::Pause));
                    }
                    if (self.player.position - target).abs() > 0.12 {
                        fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                    }
                }
                if self.drift.rate != 1.0 || self.player.rate != 1.0 {
                    fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
                }
                self.drift.reset_rate();
                self.drift.over_seek_since = None;
                self.drift_samples.clear();
                self.raw_drift_ms = 0.0;
                self.smoothed_drift_ms = 0.0;
                self.catching_drift_since = None;
                self.local_rate = 1.0;
                if let Some(item) = item {
                    self.anchor = Some(Anchor {
                        item_id: item,
                        playlist_item_id: cmd.playlist_item_id.clone(),
                        when_ms: cmd.when_ms,
                        position_ticks: cmd.position_ticks,
                        playing: false,
                        set_at: now,
                    });
                }
                self.drift.suppress_until = now + 600.0;
                self.ready_generation = self.ready_generation.wrapping_add(1);
                self.last_cmd_apply_at = now;
            }
            PlaybackCommand::Stop => {
                if self.player.item_id.is_some() {
                    fx.push(Effect::Player(PlayerCommand::Stop));
                }
                self.anchor = None;
                self.pending = None;
                self.drift = DriftState { rate: 1.0, ..DriftState::default() };
                self.drift_samples.clear();
                self.last_drift_ms = 0.0;
                self.raw_drift_ms = 0.0;
                self.smoothed_drift_ms = 0.0;
                self.catching_drift_since = None;
                self.local_rate = 1.0;
                self.group_state = GroupState::Idle;
                self.group_state_since = now;
                if let Some(g) = self.group.as_mut() {
                    g.state = GroupState::Idle;
                }
                self.buffering_reported = false;
                self.buffering_since = None;
                self.watchdog_attempts = 0;
                self.last_cmd_apply_at = now;
            }
        }
    }

    // ── Main tick ────────────────────────────────────────────────────────────────────────

    pub fn tick(&mut self, now: f64, player: &PlayerReport) -> Vec<Effect> {
        self.now = now;
        self.player = player.clone();
        if self.player.rate <= 0.0 {
            self.player.rate = 1.0;
        }
        let mut fx = Vec::new();
        if !self.started {
            return fx;
        }

        if !self.ws_connected && !self.ws_connecting && now >= self.next_ws_at {
            self.connect_ws(now, &mut fx);
        }

        if !self.clock_in_flight && now >= self.next_clock_at {
            self.clock_in_flight = true;
            self.dispatch(&mut fx, HttpKind::UtcTime, Ack::Immediate);
        }

        if now >= self.next_sessions_poll && !self.sessions_in_flight {
            self.sessions_in_flight = true;
            self.next_sessions_poll = now + self.cfg.sessions_poll_ms;
            self.dispatch(&mut fx, HttpKind::GetSessions, Ack::Immediate);
        }

        let now_retries: Vec<Retry> = {
            let mut due = Vec::new();
            let mut keep = Vec::new();
            for r in self.retries.drain(..) {
                if r.at <= now { due.push(r); } else { keep.push(r); }
            }
            self.retries = keep;
            due
        };
        for r in now_retries {
            let kind = r.inflight.kind.clone();
            let attempts = r.inflight.attempts;
            let ack = self.ack_for(&kind);
            self.dispatch_attempt(&mut fx, kind, ack, attempts + 1);
        }

        let expired: Vec<u64> = self
            .inflight
            .iter()
            .filter(|(_, inf)| inf.deadline <= now)
            .map(|(id, _)| *id)
            .collect();
        for id in expired {
            let Some(inf) = self.inflight.remove(&id) else { continue };
            let kind = inf.kind.clone();
            if self.is_verify_kind(&kind) && inf.attempts < self.cfg.max_retries {
                self.verify_after_failure(now, kind, inf.attempts, &mut fx);
            } else if self.should_retry(&kind) && inf.attempts < self.cfg.max_retries {
                self.retry_count = self.retry_count.saturating_add(1);
                self.retries.push(Retry { at: now, inflight: inf });
            } else {
                self.handle_http_failure(&kind, "timed out", None, &mut fx);
            }
        }

        // Ack waiters: a request reached the server but no matching state update arrived.
        let waiters = std::mem::take(&mut self.ack_waiters);
        let mut remaining = Vec::new();
        let mut need_group_get = false;
        for w in waiters {
            if w.deadline > now {
                remaining.push(w);
                continue;
            }
            // Never blindly re-send: verify with GET /SyncPlay/{id}; resolve_verify decides
            // whether one idempotent retry is warranted.
            self.verify_queue.push(Verify { kind: w.kind.clone(), ack: w.ack.clone(), attempts: w.attempts, created_at: now });
            need_group_get = true;
        }
        remaining.extend(std::mem::take(&mut self.ack_waiters));
        self.ack_waiters = remaining;
        if need_group_get {
            if let Some(gid) = self.group_id().map(str::to_string).or_else(|| self.joining_group.clone()).or_else(|| match self.verify_queue.last().map(|v| &v.kind) { Some(HttpKind::JoinGroup { group_id }) => Some(group_id.clone()), _ => None }) {
                self.dispatch(&mut fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
            }
        }

        self.apply_due(now, &mut fx);

        if self.in_group && let Some(item) = self.current_item_id() {
            if !self.player.has_item(&item) && self.pending.as_ref().is_none_or(|p| p.cmd.command != PlaybackCommand::Stop) {
                let pos = self.expected_position(now).unwrap_or(0.0);
                let paused = self.group_state != GroupState::Playing
                    || self.pending.as_ref().is_some_and(|p| p.cmd.command != PlaybackCommand::Unpause);
                self.load_item(now, &item, pos, paused, &mut fx);
            }
        }

        self.tick_buffering(now, &mut fx);
        self.tick_remote_activity(now);

        if !self.in_group {
            if self.ui_open && now >= self.next_groups_poll_at && !self.groups_loading {
                self.groups_loading = true;
                if !self.groups_loaded { self.groups_first_request_at = Some(now); }
                self.next_groups_poll_at = now + self.cfg.groups_poll_ms;
                self.dispatch(&mut fx, HttpKind::ListGroups, Ack::Immediate);
            }
            self.update_label(now);
            return self.finalize(now, fx);
        }

        if let Some(at) = self.one_shot_ready_at {
            if now >= at {
                self.one_shot_ready_at = None;
                if matches!(self.group_state, GroupState::Playing | GroupState::Paused)
                    && self.pending.as_ref().is_none_or(|p| p.execute_at_local <= now)
                    && now - self.last_oneshot_ready_at >= 8_000.0
                {
                    self.last_oneshot_ready_at = now;
                    self.emit_ready(now, &mut fx, !self.player.paused);
                }
            }
        }

        match self.group_state {
            GroupState::Waiting => self.tick_waiting(now, &mut fx),
            GroupState::Playing => self.tick_playing(now, &mut fx),
            GroupState::Paused => self.tick_paused(now, &mut fx),
            GroupState::Idle => {}
        }

        if now >= self.next_heartbeat {
            self.next_heartbeat = now + self.cfg.heartbeat_interval_ms;
            self.send_heartbeat(now, &mut fx);
        }

        self.tick_peers(now, &mut fx);

        if let Some(at) = self.group_refresh_at {
            if now >= at {
                self.group_refresh_at = None;
                if let Some(gid) = self.group_id().map(str::to_string) {
                    self.dispatch(&mut fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
                }
            }
        }

        self.update_label(now);
        self.finalize(now, fx)
    }

    fn verify_after_failure(&mut self, now: f64, kind: HttpKind, attempts: u32, fx: &mut Vec<Effect>) {
        self.verify_queue.push(Verify { kind: kind.clone(), ack: self.ack_for(&kind), attempts, created_at: now });
        if let Some(gid) = self.group_id().map(str::to_string).or_else(|| self.joining_group.clone()).or_else(|| match &kind { HttpKind::JoinGroup { group_id } => Some(group_id.clone()), _ => None }) {
            self.dispatch(fx, HttpKind::GetGroup { group_id: gid }, Ack::Immediate);
        }
    }

    fn tick_waiting(&mut self, now: f64, fx: &mut Vec<Effect>) {
        let scheduled_future = self.pending.as_ref().is_some_and(|p| p.execute_at_local > now);
        if scheduled_future {
            return;
        }
        let item_ok = self.current_item_matches();
        let ready_player = item_ok && self.player.loaded && !self.player.buffering;
        if ready_player {
            let target = self.expected_position(now).unwrap_or(self.player.position);
            if !self.player.paused {
                fx.push(Effect::Player(PlayerCommand::Pause));
                self.drift.suppress_until = now + 200.0;
                return;
            }
            let position_ok = (self.player.position - target).abs() <= 0.75
                || now - self.last_cmd_apply_at > 900.0
                || now - self.drift.last_seek_at > 900.0;
            // Report Ready exactly once per Waiting episode (or after a PlayQueue/Seek changed the
            // generation); never on a periodic timer. Failed Ready requests are verified with
            // GET /SyncPlay/{id} and retried only if the server still shows Waiting.
            if position_ok && self.last_ready_generation != self.ready_generation {
                self.last_ready_generation = self.ready_generation;
                self.emit_ready(now, fx, false);
            }
        }
        // Stuck in Waiting: no autonomous Unpause (that can bounce the group). SetIgnoreWait is
        // only ever sent for our own genuinely long buffering (see tick_buffering).
        if now - self.group_state_since >= self.cfg.wait_watchdog_ms && self.watchdog_attempts == 0 {
            self.watchdog_attempts = 1;
        }
    }

    fn smoothed_drift(&mut self, now: f64, raw_ms: f64) -> f64 {
        self.drift_samples.push_back((now, raw_ms));
        let cutoff = now - self.cfg.drift_window_ms;
        while self.drift_samples.front().is_some_and(|(t, _)| *t < cutoff) {
            self.drift_samples.pop_front();
        }
        while self.drift_samples.len() > 400 {
            self.drift_samples.pop_front();
        }
        let span = self.drift_samples.front().map(|(t, _)| now - *t).unwrap_or(0.0);
        if self.drift_samples.len() < 3 || span < 300.0 {
            return raw_ms;
        }
        let mut vals: Vec<f64> = self.drift_samples.iter().map(|(_, e)| *e).collect();
        vals.sort_by(|a, b| a.total_cmp(b));
        let mid = vals.len() / 2;
        if vals.len() % 2 == 0 { (vals[mid - 1] + vals[mid]) / 2.0 } else { vals[mid] }
    }

    fn tick_playing(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if !self.current_item_matches() || !self.player.loaded {
            self.drift.paused_since = None;
            return;
        }
        let Some(expected) = self.expected_position(now) else { return };
        if self.pending.as_ref().is_some_and(|p| p.cmd.command == PlaybackCommand::Unpause && p.execute_at_local > now) {
            return;
        }
        if self.player.paused && !self.player.buffering {
            let paused_by_user_request = self.pause_requested_until > now
                || self.ack_waiters.iter().any(|w| matches!(w.kind, HttpKind::Pause));
            if paused_by_user_request {
                self.drift.paused_since = None;
                return;
            }
            let since = self.drift.paused_since.unwrap_or(now);
            self.drift.paused_since = Some(since);
            if now - since >= 700.0 && now - self.last_cmd_apply_at >= 700.0 {
                // Local-only recovery from a missed Unpause: never send Ready here.
                fx.push(Effect::Player(PlayerCommand::Play));
                if (self.player.position - expected).abs() > 0.3 {
                    fx.push(Effect::Player(PlayerCommand::Seek { position: expected }));
                    self.seek_count = self.seek_count.saturating_add(1);
                    self.last_correction = Some(("seek".into(), (expected - self.player.position) * 1000.0, now));
                }
                self.drift.suppress_until = now + 900.0;
                self.drift.paused_since = None;
                self.drift.reset_rate();
                self.local_rate = 1.0;
                self.drift_samples.clear();
                self.raw_drift_ms = 0.0;
                self.smoothed_drift_ms = 0.0;
            }
            return;
        }
        self.drift.paused_since = None;
        if self.player.buffering || now < self.drift.suppress_until || now < self.last_cmd_apply_at + 250.0 {
            if self.player.buffering {
                self.drift_samples.clear();
            }
            return;
        }
        let raw_error_ms = (self.player.position - expected) * 1000.0;
        let error_ms = self.smoothed_drift(now, raw_error_ms);
        self.raw_drift_ms = raw_error_ms;
        self.smoothed_drift_ms = error_ms;
        self.last_drift_ms = error_ms;
        let abs = error_ms.abs();
        let abs_raw = raw_error_ms.abs();

        // Sustained-drift timer for the human "Catching up…" label (stricter than corrections).
        if abs >= self.cfg.seek_threshold_ms {
            self.catching_drift_since.get_or_insert(now);
            self.catching_clear_since = None;
        } else {
            self.catching_drift_since = None;
            self.catching_clear_since = Some(now);
        }

        // Active rate nudge: exit with hysteresis at the lower threshold or on sign flip.
        if self.drift.rate != 1.0 {
            let dir = self.drift.direction;
            if abs <= self.cfg.drift_rate_exit_ms || (dir > 0 && error_ms < 0.0) || (dir < 0 && error_ms > 0.0) {
                fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
                self.drift.reset_rate();
                self.local_rate = 1.0;
                self.last_correction = Some(("rate reset".into(), 0.0, now));
            }
        }

        // Hard seek only on the smoothed estimate, sustained for a short confirmation, or when a
        // raw jump is enormous (e.g. decoder jump/seek glitch).
        if abs >= self.cfg.seek_threshold_ms {
            let over_since = self.drift.over_seek_since.get_or_insert(now);
            let sustained = now - *over_since >= 300.0;
            let cooled = now - self.drift.last_seek_at >= self.cfg.seek_cooldown_ms * 0.5;
            if (sustained || abs_raw >= self.cfg.hard_seek_ms) && cooled {
                let size_ms = (expected - self.player.position) * 1000.0;
                fx.push(Effect::Player(PlayerCommand::Seek { position: expected }));
                if self.drift.rate != 1.0 || self.player.rate != 1.0 {
                    fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
                }
                self.drift.reset_rate();
                self.local_rate = 1.0;
                self.drift.over_seek_since = None;
                self.drift.last_seek_at = now;
                self.drift.suppress_until = now + self.cfg.seek_cooldown_ms;
                self.drift.seek_votes = 0;
                self.seek_count = self.seek_count.saturating_add(1);
                self.last_correction = Some(("seek".into(), size_ms, now));
                self.drift_samples.clear();
                self.raw_drift_ms = 0.0;
                self.smoothed_drift_ms = 0.0;
                self.last_drift_ms = 0.0;
                self.catching_drift_since = None;
            }
            return;
        }
        self.drift.over_seek_since = None;
        self.drift.seek_votes = 0;

        // Gentle rate nudge with enter/exit hysteresis.
        let active = self.drift.rate != 1.0;
        if (active && abs >= self.cfg.rate_threshold_ms) || (!active && abs >= self.cfg.rate_threshold_ms) {
            let delta = (error_ms / self.cfg.rate_horizon_ms).clamp(-self.cfg.max_rate_delta, self.cfg.max_rate_delta);
            let rate = 1.0 - delta;
            let dir = if delta > 0.0 { 1 } else { -1 };
            if (rate - self.drift.rate).abs() >= 0.004 || self.drift.direction != dir {
                fx.push(Effect::Player(PlayerCommand::SetRate(rate)));
                self.drift.rate = rate;
                self.drift.direction = dir;
                self.local_rate = rate;
                self.nudge_count = self.nudge_count.saturating_add(1);
                self.last_correction = Some(("rate".into(), rate, now));
            }
        }
    }

    fn tick_paused(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if !self.current_item_matches() || !self.player.loaded || self.player.buffering {
            return;
        }
        if self.pending.as_ref().is_some_and(|p| p.execute_at_local > now) {
            return;
        }
        if !self.player.paused {
            let since = self.drift.playing_while_paused_since.unwrap_or(now);
            self.drift.playing_while_paused_since = Some(since);
            if now - since >= 450.0 {
                fx.push(Effect::Player(PlayerCommand::Pause));
                if let Some(target) = self.expected_position(now) {
                    if (self.player.position - target).abs() > 0.25 {
                        fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                    }
                }
                self.drift.playing_while_paused_since = None;
                self.drift.suppress_until = now + 400.0;
            }
        } else {
            self.drift.playing_while_paused_since = None;
            if let Some(target) = self.expected_position(now) {
                if (self.player.position - target).abs() > 0.75 && now - self.drift.last_seek_at > 700.0 {
                    fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                    self.drift.last_seek_at = now;
                    self.drift.suppress_until = now + 500.0;
                }
            }
        }
    }

    fn tick_buffering(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if !self.in_group {
            return;
        }
        let item_ok = self.current_item_matches();
        let buffering = self.player.loaded && self.player.buffering && item_ok;
        if buffering {
            let since = self.buffering_since.unwrap_or(now);
            self.buffering_since = Some(since);
            // Anything the engine itself caused (correction seek, rate nudge, applying a server
            // command, item load) gets a grace window; mpv's brief seek/cache churn must never
            // reach the group as a Buffering request.
            if now < self.self_caused_until {
                if !self.buffering_episode_counted {
                    self.buffering_episode_counted = true;
                    self.buffering_suppressed = self.buffering_suppressed.saturating_add(1);
                }
                return;
            }
            if !self.buffering_reported
                && now - since >= self.cfg.buffering_debounce_ms
                && now - self.last_buffer_report_at >= self.cfg.buffering_report_min_gap_ms
                && self.group_state == GroupState::Playing
            {
                if let Some(pid) = self.current_playlist_id() {
                    let ticks = secs_to_ticks(self.player.position);
                    self.last_buffer_report_at = now;
                    self.buffering_reported = true;
                    self.buffering_reports = self.buffering_reports.saturating_add(1);
                    self.dispatch(fx, HttpKind::Buffering {
                        when_ms: self.clock.to_server_ms(now),
                        position_ticks: ticks,
                        is_playing: !self.player.paused,
                        playlist_item_id: pid,
                    }, Ack::Immediate);
                    self.drift.reset_rate();
                    self.local_rate = 1.0;
                    self.drift_samples.clear();
                }
            }
            if !self.ignore_wait && now - since >= self.cfg.buffering_ignore_wait_ms {
                self.ignore_wait = true;
                self.dispatch(fx, HttpKind::SetIgnoreWait { ignore: true }, Ack::Immediate);
            }
            return;
        }
        self.buffering_since = None;
        self.buffering_episode_counted = false;
        if self.buffering_reported {
            self.buffering_reported = false;
            if self.player.loaded && item_ok {
                if self.ignore_wait {
                    self.ignore_wait = false;
                    self.dispatch(fx, HttpKind::SetIgnoreWait { ignore: false }, Ack::Immediate);
                }
                if let Some(target) = self.expected_position(now) {
                    if (self.player.position - target).abs() > 0.3 {
                        fx.push(Effect::Player(PlayerCommand::Seek { position: target }));
                    }
                }
                if !self.player.paused {
                    fx.push(Effect::Player(PlayerCommand::Play));
                }
                self.emit_ready(now, fx, !self.player.paused);
                self.drift.suppress_until = now + self.cfg.self_cause_suppress_ms;
                self.drift.reset_rate();
                self.local_rate = 1.0;
                self.drift_samples.clear();
            }
        }
    }

    fn emit_ready(&mut self, now: f64, fx: &mut Vec<Effect>, is_playing: bool) {
        let Some(pid) = self.current_playlist_id() else { return };
        let ticks = secs_to_ticks(self.player.position);
        self.last_ready_at = now;
        self.last_ready_generation = self.ready_generation;
        self.dispatch(fx, HttpKind::Ready {
            when_ms: self.clock.to_server_ms(now),
            position_ticks: ticks,
            is_playing,
            playlist_item_id: pid,
        }, Ack::Immediate);
    }

    fn other_participants(&self) -> Vec<String> {
        let mut others: Vec<String> = self.participants_vec()
            .into_iter()
            .filter(|p| !p.eq_ignore_ascii_case(&self.identity.user_name))
            .collect();
        others.sort();
        others.dedup();
        others
    }

    fn desired_label(&self, now: f64) -> UiLabel {
        if !self.started || !self.in_group {
            return UiLabel::default();
        }
        if !self.ws_connected {
            return UiLabel { kind: UiLabelKind::Reconnecting, text: "Reconnecting…".into() };
        }
        let buffering_wait = self.group_state == GroupState::Waiting
            && (self.last_state_reason.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("Buffer"))
                || self.peers.values().any(|p| p.heartbeat.buffering && now - p.received_at <= self.cfg.peer_stale_ms));
        let self_buffering = self.buffering_reported || (self.player.buffering && now >= self.self_caused_until);
        if buffering_wait && !self_buffering {
            let others = self.other_participants();
            if let Some(since) = self.waiting_label_since {
                if now - since >= 300.0 && !others.is_empty() {
                    let name = if let Some(p) = self.peers.values().find(|p| p.heartbeat.buffering && now - p.received_at <= self.cfg.peer_stale_ms) {
                        if p.heartbeat.user_name.is_empty() { "others".into() } else { p.heartbeat.user_name.clone() }
                    } else if others.len() == 1 {
                        others[0].clone()
                    } else {
                        "others".into()
                    };
                    return UiLabel { kind: UiLabelKind::WaitingFor, text: format!("Waiting for {name}…") };
                }
            }
        }
        if let Some(since) = self.catching_drift_since {
            if now - since >= self.cfg.catching_up_ms {
                return UiLabel { kind: UiLabelKind::CatchingUp, text: "Catching up…".into() };
            }
        }
        UiLabel::watching_with(&self.participants_vec(), &self.identity.user_name)
    }

    fn update_label(&mut self, now: f64) {
        if !self.in_group || !self.started {
            if self.ui_label.kind != UiLabelKind::None {
                self.ui_label = UiLabel::default();
                self.ui_label_since = now;
            }
            self.waiting_label_since = None;
            return;
        }
        let waiting = self.group_state == GroupState::Waiting
            && !self.other_participants().is_empty()
            && (self.last_state_reason.as_deref().is_some_and(|r| r.eq_ignore_ascii_case("Buffer"))
                || self.peers.values().any(|p| p.heartbeat.buffering && now - p.received_at <= self.cfg.peer_stale_ms));
        if waiting {
            self.waiting_label_since.get_or_insert(now);
        } else {
            self.waiting_label_since = None;
        }
        let desired = self.desired_label(now);
        if desired.kind != self.ui_label.kind {
            let dwell = now - self.ui_label_since;
            let urgent = matches!(desired.kind, UiLabelKind::Reconnecting);
            if urgent || dwell >= self.cfg.label_min_dwell_ms || self.ui_label.kind == UiLabelKind::None {
                // Keep the old text briefly? The frame rebuild naturally replaces it; width is fixed.
                self.ui_label = desired;
                self.ui_label_since = now;
            }
        } else if desired.text != self.ui_label.text {
            // Same state, participant name/count changed: update copy in place without changing
            // state (the pill has a fixed width so this is not a layout shift).
            self.ui_label = desired;
        }
    }

    // ── Side channel ─────────────────────────────────────────────────────────────────────

    fn send_heartbeat(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if !self.in_group {
            return;
        }
        let targets: Vec<String> = self
            .dir
            .values()
            .filter(|d| d.session_id != self.own_session_id.as_deref().unwrap_or(""))
            .filter(|d| !eq_id(&d.device_id, &self.identity.device_id))
            .filter(|d| now - d.seen_at < 30_000.0)
            .take(8)
            .map(|d| d.session_id.clone())
            .collect();
        if targets.is_empty() {
            return;
        }
        self.heartbeat_seq = self.heartbeat_seq.saturating_add(1);
        let hb = PeerHeartbeat {
            seq: self.heartbeat_seq,
            device_id: self.identity.device_id.clone(),
            user_name: self.identity.user_name.clone(),
            group_id: self.group_id().map(str::to_string),
            playlist_item_id: self.current_playlist_id(),
            item_id: self.current_item_id(),
            position_ticks: secs_to_ticks(self.player.position),
            paused: self.player.paused,
            buffering: self.player.buffering && (self.buffering_reported || now >= self.self_caused_until),
            rate: self.player.rate.max(0.1),
            duration_secs: self.player.duration.max(0.0),
            server_time_ms: self.clock.to_server_ms(now),
        };
        let text = hb.to_json();
        for session_id in targets {
            let kind = HttpKind::SendMessage {
                session_id,
                header: WATCH_MESSAGE_HEADER.to_string(),
                text: text.clone(),
            };
            self.dispatch_fire_and_forget(fx, kind);
        }
    }

    fn handle_peer_message(&mut self, now: f64, text: &str) {
        let Some(hb) = PeerHeartbeat::parse(text) else {
            self.malformed = self.malformed.saturating_add(1);
            return;
        };
        if hb.device_id.is_empty() || eq_id(&hb.device_id, &self.identity.device_id) {
            return;
        }
        let entry = self.peers.entry(hb.device_id.clone()).or_insert_with(|| Peer {
            heartbeat: hb.clone(),
            received_at: now,
            score: 0,
            last_seq: 0,
        });
        if hb.seq > entry.last_seq {
            entry.last_seq = hb.seq;
            entry.heartbeat = hb;
            entry.received_at = now;
        } else if now - entry.received_at > self.cfg.peer_stale_ms {
            entry.received_at = now;
        }
    }

    fn tick_peers(&mut self, now: f64, fx: &mut Vec<Effect>) {
        if !self.in_group {
            self.peer_mismatch_since = None;
            return;
        }
        let my_group = self.group_id().map(str::to_string);
        let my_item = self.current_item_id();
        let my_playlist = self.current_playlist_id();
        let server_now = self.clock.to_server_ms(now);
        let mut positions: Vec<f64> = Vec::new();
        let mut all_paused = true;
        let mut any = false;
        for p in self.peers.values() {
            let fresh = now - p.received_at <= self.cfg.peer_stale_ms;
            let hb = &p.heartbeat;
            let same_group = match (&hb.group_id, &my_group) {
                (Some(a), Some(b)) => eq_id(a, b),
                _ => false,
            };
            let same_item = match (&hb.item_id, &my_item) {
                (Some(a), Some(b)) => eq_id(a, b),
                _ => false,
            };
            let same_playlist = match (&hb.playlist_item_id, &my_playlist) {
                (Some(a), Some(b)) => eq_id(a, b),
                _ => true,
            };
            if !fresh || !same_group || !same_item || !same_playlist {
                continue;
            }
            let elapsed = ((server_now - hb.server_time_ms).max(0.0) / 1000.0) * hb.rate;
            let mut pos = ticks_to_secs(hb.position_ticks) + if hb.paused { 0.0 } else { elapsed };
            if self.player.duration > 1.0 {
                pos = pos.clamp(0.0, self.player.duration);
            }
            positions.push(pos);
            all_paused &= hb.paused;
            any = true;
        }
        if !any {
            self.peer_mismatch_since = None;
            return;
        }
        positions.sort_by(|a, b| a.total_cmp(b));
        let median = positions[positions.len() / 2];
        let my_pos = self.player.position;
        let state_mismatch = self.player.paused != all_paused;
        let pos_error_ms = (my_pos - median).abs() * 1000.0;
        let error_ms = (my_pos - median) * 1000.0;
        // Peers are a fallback only: the server channel must be genuinely silent, we must not
        // be inside a self-caused correction grace window, and no server command is pending.
        // Only take peer consensus when the server channel cannot keep us anchored (WS down or
        // no server anchor yet); otherwise the authoritative server timeline and our own drift
        // corrector already handle it and peers would just fight them.
        let server_quiet = (!self.ws_connected || self.anchor.is_none())
            && now - self.last_server_update >= self.cfg.peer_authority_grace_ms
            && now >= self.self_caused_until;
        let mismatch = server_quiet
            && (state_mismatch || pos_error_ms >= self.cfg.peer_repair_threshold_ms)
            && now - self.last_peer_repair_at >= 2_500.0
            && self.pending.as_ref().is_none_or(|p| p.execute_at_local <= now);
        if !mismatch {
            self.peer_mismatch_since = None;
            return;
        }
        let since = self.peer_mismatch_since.unwrap_or(now);
        self.peer_mismatch_since = Some(since);
        if now - since < self.cfg.peer_confirm_ms {
            return;
        }
        self.drift.reset_rate();
        self.drift.suppress_until = now + self.cfg.self_cause_suppress_ms;
        self.drift.last_seek_at = now;
        self.drift_samples.clear();
        self.last_drift_ms = 0.0;
        self.raw_drift_ms = 0.0;
        self.smoothed_drift_ms = 0.0;
        self.catching_drift_since = None;
        self.local_rate = 1.0;
        if all_paused {
            if !self.player.paused {
                fx.push(Effect::Player(PlayerCommand::Pause));
            }
            if pos_error_ms > 250.0 {
                fx.push(Effect::Player(PlayerCommand::Seek { position: median }));
                self.seek_count = self.seek_count.saturating_add(1);
                self.last_correction = Some(("peer seek".into(), error_ms, now));
            }
        } else {
            if self.player.paused {
                fx.push(Effect::Player(PlayerCommand::Play));
            }
            if pos_error_ms > 250.0 {
                fx.push(Effect::Player(PlayerCommand::Seek { position: median }));
                self.seek_count = self.seek_count.saturating_add(1);
                self.last_correction = Some(("peer seek".into(), error_ms, now));
            }
        }
        fx.push(Effect::Player(PlayerCommand::SetRate(1.0)));
        if let (Some(item), Some(pid)) = (my_item, my_playlist.clone()) {
            self.anchor = Some(Anchor {
                item_id: item,
                playlist_item_id: pid,
                when_ms: server_now,
                position_ticks: secs_to_ticks(median),
                playing: !all_paused,
                set_at: now,
            });
        }
        self.peer_repairs = self.peer_repairs.saturating_add(1);
        self.last_peer_repair_at = now;
        self.peer_mismatch_since = None;
        for p in self.peers.values_mut() {
            if now - p.received_at <= self.cfg.peer_stale_ms {
                p.score = p.score.saturating_add(1);
            }
        }
        let _ = error_ms;
    }

    // ── Ack matching ─────────────────────────────────────────────────────────────────────

    fn mark_acked_join(&mut self, group_id: &str) {
        self.ack_waiters.retain(|w| match &w.ack {
            Ack::Join(a) => !(a.is_empty() || group_id.is_empty() || eq_id(a, group_id)),
            _ => true,
        });
    }

    fn mark_acked_command(&mut self, cmd: PlaybackCommand) {
        self.ack_waiters.retain(|w| !matches!(&w.ack, Ack::Playback(c) if *c == cmd));
    }

    fn mark_acked_state(&mut self, state: GroupState, reason: Option<&str>) {
        let r = reason.unwrap_or("");
        self.ack_waiters.retain(|w| {
            let Ack::Playback(c) = &w.ack else { return true };
            let done = match c {
                PlaybackCommand::Pause => matches!(state, GroupState::Paused | GroupState::Waiting | GroupState::Idle) || r.eq_ignore_ascii_case("Pause"),
                PlaybackCommand::Unpause => matches!(state, GroupState::Playing) || r.eq_ignore_ascii_case("Unpause"),
                PlaybackCommand::Seek => matches!(state, GroupState::Waiting | GroupState::Paused) || r.eq_ignore_ascii_case("Seek"),
                PlaybackCommand::Stop => state == GroupState::Idle || r.eq_ignore_ascii_case("Stop"),
            };
            !done
        });
    }

    fn mark_acked_queue(&mut self) {
        self.ack_waiters.retain(|w| {
            !matches!(
                w.kind,
                HttpKind::SetNewQueue { .. } | HttpKind::SetPlaylistItem { .. } | HttpKind::NextItem { .. } | HttpKind::PreviousItem { .. }
            )
        });
    }

    // ── Status ───────────────────────────────────────────────────────────────────────────

    fn people_for(&self, names: &[String]) -> Vec<PersonInfo> {
        names.iter().map(|name| {
            if name.eq_ignore_ascii_case(&self.identity.user_name) {
                return PersonInfo {
                    name: name.clone(),
                    user_id: (!self.identity.user_id.is_empty()).then(|| self.identity.user_id.clone()),
                    image_tag: self.own_image_tag.clone(),
                };
            }
            let mut user_id = None;
            let mut image_tag = None;
            for d in self.sessions_all.values() {
                if d.user_name.eq_ignore_ascii_case(name) {
                    if user_id.is_none() && !d.user_id.is_empty() { user_id = Some(d.user_id.clone()); }
                    if image_tag.is_none() && d.image_tag.is_some() { image_tag = d.image_tag.clone(); }
                }
            }
            PersonInfo { name: name.clone(), user_id, image_tag }
        }).collect()
    }

    fn group_rows(&self) -> Vec<GroupRow> {
        let mut rows = Vec::new();
        for g in &self.groups {
            if g.participants.is_empty() {
                continue;
            }
            if self.in_group && self.group_id().is_some_and(|id| eq_id(id, &g.group_id)) {
                continue;
            }
            // Ghost groups: hide parties with zero participants or whose only participant is us.
            if g.participants.iter().all(|p| p.eq_ignore_ascii_case(&self.identity.user_name)) {
                continue;
            }
            let mut title = String::new();
            let mut subtitle = String::new();
            let mut paused = g.state == GroupState::Paused;
            let mut watching = false;
            'participants: for p in &g.participants {
                for d in self.sessions_all.values() {
                    if !d.user_name.eq_ignore_ascii_case(p) {
                        continue;
                    }
                    if let Some(item_id) = &d.item_id {
                        watching = true;
                        paused = d.paused;
                        let is_episode = d.item_kind.as_deref().is_some_and(|k| k.eq_ignore_ascii_case("Episode"))
                            || d.series_name.is_some();
                        if is_episode {
                            title = d.series_name.clone().or_else(|| d.item_title.clone()).unwrap_or_else(|| "Episode".into());
                            let ep = format!(
                                "S{}E{}",
                                d.season.unwrap_or(0).max(1),
                                d.episode.unwrap_or(0).max(1),
                            );
                            subtitle = ep;
                        } else {
                            title = d.item_title.clone().unwrap_or_else(|| "Something".into());
                            subtitle = String::new();
                        }
                        let _ = item_id;
                        break 'participants;
                    }
                }
            }
            if !watching {
                title = g.group_name.clone();
                subtitle = "Starting soon".into();
            }
            rows.push(GroupRow {
                group_id: g.group_id.clone(),
                group_name: g.group_name.clone(),
                state: g.state,
                participants: g.participants.clone(),
                people: self.people_for(&g.participants),
                title,
                subtitle,
                paused,
                watching,
            });
        }
        rows.sort_by(|a, b| a.group_name.to_lowercase().cmp(&b.group_name.to_lowercase()));
        rows
    }

    pub fn status(&self, now: f64) -> Status {
        let ws_connected = self.ws_connected;
        let clock_synced = self.clock.synced(now);
        let error = self.error.clone();
        let err_abs = self.last_drift_ms.abs();
        let health = if !self.started {
            SyncHealth::Idle
        } else if !self.in_group {
            if !ws_connected { SyncHealth::Connecting } else { SyncHealth::Idle }
        } else if !ws_connected {
            if self.ws_attempt == 0 { SyncHealth::Connecting } else { SyncHealth::Degraded }
        } else if !clock_synced {
            SyncHealth::Connecting
        } else if error.is_some() {
            SyncHealth::Degraded
        } else if self.pending.is_some() || self.group_state == GroupState::Waiting || now < self.drift.suppress_until {
            SyncHealth::Adjusting
        } else if err_abs >= self.cfg.seek_threshold_ms {
            SyncHealth::Degraded
        } else if err_abs > self.cfg.rate_threshold_ms || (self.drift.rate - 1.0).abs() > 0.001 || self.buffering_reported {
            SyncHealth::Adjusting
        } else {
            SyncHealth::Synced
        };
        let expected = self.expected_position(now);
        let mut peers: Vec<PeerStatus> = Vec::new();
        for (device, p) in &self.peers {
            let hb = &p.heartbeat;
            let fresh = now - p.received_at <= self.cfg.peer_stale_ms;
            let elapsed = ((self.clock.to_server_ms(now) - hb.server_time_ms).max(0.0) / 1000.0) * hb.rate;
            let pos = ticks_to_secs(hb.position_ticks) + if hb.paused { 0.0 } else { elapsed };
            let in_group = match (&hb.group_id, self.group_id()) {
                (Some(a), Some(b)) => eq_id(a, b),
                _ => false,
            };
            let drift_ms = expected.map(|e| (pos - e) * 1000.0).unwrap_or(0.0);
            peers.push(PeerStatus {
                user_name: if hb.user_name.is_empty() { "Splice viewer".into() } else { hb.user_name.clone() },
                device_id: device.clone(),
                in_group,
                paused: hb.paused,
                buffering: hb.buffering,
                position: pos.max(0.0),
                heartbeat_server_ms: hb.server_time_ms,
                score: p.score,
                fresh,
                drift_ms,
            });
        }
        peers.sort_by(|a, b| a.user_name.cmp(&b.user_name).then(a.device_id.cmp(&b.device_id)));
        let mut participants: Vec<String> = self.group.as_ref().map(|g| g.participants.clone()).unwrap_or_default();
        participants.sort();
        participants.dedup();
        if let Some(pos) = participants.iter().position(|p| p.eq_ignore_ascii_case(&self.identity.user_name)) {
            let me = participants.remove(pos);
            participants.insert(0, me);
        }
        let people = self.people_for(&participants);
        Status {
            started: self.started,
            in_group: self.in_group,
            group_id: self.group_id().map(str::to_string),
            group_name: self.group.as_ref().map(|g| g.group_name.clone()).unwrap_or_default(),
            group_state: self.group_state,
            participants,
            people,
            peers,
            health,
            offset_ms: self.clock.offset_ms(),
            rtt_ms: self.clock.rtt_ms(),
            clock_samples: self.clock.sample_count(),
            clock_synced,
            ws_connected,
            ws_attempts: self.ws_attempt,
            drift_ms: self.smoothed_drift_ms,
            rate: self.local_rate,
            paused: self.player.paused,
            buffering: self.player.buffering,
            pending_requests: self.ack_waiters.len() + self.inflight.len(),
            watchdog_actions: self.wait_watchdog_actions,
            peer_repairs: self.peer_repairs,
            malformed: self.malformed,
            error,
            label: self.ui_label.clone(),
            groups: self.group_rows(),
            groups_loaded: self.groups_loaded,
            groups_loading: self.groups_loading,
            groups_spinner: !self.groups_loaded && self.groups_loading
                && self.groups_first_request_at.is_some_and(|t| now - t >= 300.0),
            raw_drift_ms: self.raw_drift_ms,
            smoothed_drift_ms: self.smoothed_drift_ms,
            last_correction: self.last_correction.as_ref().map(|(k, size, at)| (k.clone(), *size, (now - *at).max(0.0))),
            seeks: self.seek_count,
            nudges: self.nudge_count,
            dropped_dupes_stale: self.dropped_dupes_stale,
            retries: self.retry_count,
            buffering_reports: self.buffering_reports,
            buffering_suppressed: self.buffering_suppressed,
            clock_jitter_ms: self.clock.jitter_ms(),
            local_rate: self.local_rate,
        }
    }

    pub fn next_wake_ms(&self, now: f64) -> Option<f64> {
        if !self.started {
            return None;
        }
        let mut next = f64::INFINITY;
        if !self.ws_connected && !self.ws_connecting {
            next = next.min(self.next_ws_at);
        }
        if !self.clock_in_flight {
            next = next.min(self.next_clock_at);
        }
        next = next.min(self.next_sessions_poll);
        if self.in_group {
            next = next.min(self.next_heartbeat);
            if let Some(p) = &self.pending {
                next = next.min(p.execute_at_local);
            }
            next = next.min(now + 100.0);
        }
        for w in &self.ack_waiters {
            next = next.min(w.deadline);
        }
        for inf in self.inflight.values() {
            next = next.min(inf.deadline);
        }
        for r in &self.retries {
            next = next.min(r.at);
        }
        if let Some(at) = self.group_refresh_at {
            next = next.min(at);
        }
        next.is_finite().then_some(next.max(now))
    }
}

fn build_request(id: u64, kind: &HttpKind) -> HttpRequest {
    let iso = |server_ms: f64| format_datetime_ms(server_ms.round() as i64);
    let mut req = HttpRequest { id, kind: kind.clone(), method: "POST".into(), path: String::new(), body: None };
    match kind {
        HttpKind::UtcTime => {
            req.method = "GET".into();
            req.path = "/GetUtcTime".into();
        }
        HttpKind::CreateGroup { name } => {
            req.path = "/SyncPlay/New".into();
            req.body = Some(json!({ "GroupName": name }));
        }
        HttpKind::JoinGroup { group_id } => {
            req.path = "/SyncPlay/Join".into();
            req.body = Some(json!({ "GroupId": group_id }));
        }
        HttpKind::LeaveGroup => req.path = "/SyncPlay/Leave".into(),
        HttpKind::ListGroups => {
            req.method = "GET".into();
            req.path = "/SyncPlay/List".into();
        }
        HttpKind::GetGroup { group_id } => {
            req.method = "GET".into();
            req.path = format!("/SyncPlay/{}", group_id);
        }
        HttpKind::Pause => req.path = "/SyncPlay/Pause".into(),
        HttpKind::Unpause => req.path = "/SyncPlay/Unpause".into(),
        HttpKind::Stop => req.path = "/SyncPlay/Stop".into(),
        HttpKind::Seek { ticks } => {
            req.path = "/SyncPlay/Seek".into();
            req.body = Some(json!({ "PositionTicks": ticks }));
        }
        HttpKind::SetNewQueue { queue, position, start_ticks } => {
            req.path = "/SyncPlay/SetNewQueue".into();
            req.body = Some(json!({
                "PlayingQueue": queue,
                "PlayingItemPosition": position,
                "StartPositionTicks": start_ticks,
            }));
        }
        HttpKind::SetPlaylistItem { playlist_item_id } => {
            req.path = "/SyncPlay/SetPlaylistItem".into();
            req.body = Some(json!({ "PlaylistItemId": playlist_item_id }));
        }
        HttpKind::NextItem { playlist_item_id } => {
            req.path = "/SyncPlay/NextItem".into();
            req.body = Some(json!({ "PlaylistItemId": playlist_item_id }));
        }
        HttpKind::PreviousItem { playlist_item_id } => {
            req.path = "/SyncPlay/PreviousItem".into();
            req.body = Some(json!({ "PlaylistItemId": playlist_item_id }));
        }
        HttpKind::Buffering { when_ms, position_ticks, is_playing, playlist_item_id } => {
            req.path = "/SyncPlay/Buffering".into();
            req.body = Some(json!({
                "When": iso(*when_ms),
                "PositionTicks": position_ticks,
                "IsPlaying": is_playing,
                "PlaylistItemId": playlist_item_id,
            }));
        }
        HttpKind::Ready { when_ms, position_ticks, is_playing, playlist_item_id } => {
            req.path = "/SyncPlay/Ready".into();
            req.body = Some(json!({
                "When": iso(*when_ms),
                "PositionTicks": position_ticks,
                "IsPlaying": is_playing,
                "PlaylistItemId": playlist_item_id,
            }));
        }
        HttpKind::Ping { ping_ms } => {
            req.path = "/SyncPlay/Ping".into();
            req.body = Some(json!({ "Ping": ping_ms }));
        }
        HttpKind::SetIgnoreWait { ignore } => {
            req.path = "/SyncPlay/SetIgnoreWait".into();
            req.body = Some(json!({ "IgnoreWait": ignore }));
        }
        HttpKind::GetSessions => {
            req.method = "GET".into();
            req.path = "/Sessions".into();
        }
        HttpKind::SendMessage { session_id, header, text } => {
            req.path = format!("/Sessions/{session_id}/Message");
            req.body = Some(json!({ "Header": header, "Text": text, "TimeoutMs": 2500 }));
        }
    }
    req
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    // One integration-style simulation of the whole sync loop against a simulated Jellyfin:
    // latency + jitter, a dropped first Unpause (self-heal), duplicated and reordered websocket
    // frames, a stale replayed command, and two injected player position errors (one hard seek,
    // one rate-nudge correction). Virtual time keeps the test fast and deterministic.
    #[test]
    fn simulated_sync_survives_latency_drops_reordering_and_drift() {
        const OFFSET: f64 = 500_000.0; // server UTC is 500 s ahead of local monotonic clock
        const GID: &str = "11111111-1111-1111-1111-111111111111";
        const ITEM: &str = "item1";
        const PLAYLIST: &str = "p1";
        const DT: f64 = 25.0;
        const END: f64 = 34_000.0;

        #[derive(Clone, Copy)]
        struct Player {
            position: f64,
            paused: bool,
            loaded: bool,
            buffering: bool,
            rate: f64,
            duration: f64,
        }
        impl Player {
            fn report(&self) -> PlayerReport {
                PlayerReport {
                    item_id: Some(ITEM.into()),
                    position: self.position,
                    duration: self.duration,
                    paused: self.paused,
                    loaded: self.loaded,
                    buffering: self.buffering,
                    rate: self.rate,
                    ended: false,
                }
            }
        }

        struct Frame {
            at: f64,
            text: String,
        }
        struct HttpResp {
            at: f64,
            id: u64,
            outcome: HttpOutcome,
        }

        struct Server {
            state: GroupState,
            anchor_pos_ticks: i64,
            anchor_when_server: f64,
            emitted: f64,
            drop_first_unpause: bool,
            unpause_sent: u32,
            frames: VecDeque<Frame>,
            frames_emitted: u32,
            reordered: u32,
            duplicated: u32,
            ws_delivered: u32,
            stale_sent: bool,
            seq: u64,
        }
        impl Server {
            fn current_ticks(&self, server_now: f64) -> i64 {
                if self.state == GroupState::Playing {
                    self.anchor_pos_ticks + ((server_now - self.anchor_when_server).max(0.0) * 10_000.0).round() as i64
                } else {
                    self.anchor_pos_ticks
                }
            }
            fn emit(&mut self, now_local: f64, base_down: f64, json: Value) {
                self.seq += 1;
                let jitter = ((self.seq * 37) % 31) as f64 - 15.0;
                let mut at = now_local + base_down + jitter;
                // Every fifth frame is duplicated; every seventh is reordered by a small delay.
                let text = json.to_string();
                if self.seq % 2 == 0 {
                    self.duplicated += 1;
                    self.frames.push_back(Frame { at: at + 130.0, text: text.clone() });
                }
                if self.seq % 3 == 0 {
                    self.reordered += 1;
                    at += 90.0;
                }
                self.frames.push_back(Frame { at, text });
            }
            fn emit_group_update(&mut self, now_local: f64, base_down: f64, ty: &str, data: Value) {
                self.emit(now_local, base_down, json!({
                    "MessageType": "SyncPlayGroupUpdate",
                    "Data": { "GroupId": GID, "Type": ty, "Data": data }
                }));
            }
            fn emit_command(&mut self, now_local: f64, base_down: f64, command: &str, when_server: f64, pos_ticks: i64, emitted_server: f64) {
                if command == "Unpause" && self.drop_first_unpause {
                    self.drop_first_unpause = false;
                    return;
                }
                self.emit(now_local, base_down, json!({
                    "MessageType": "SyncPlayCommand",
                    "Data": {
                        "GroupId": GID,
                        "PlaylistItemId": PLAYLIST,
                        "When": format_datetime_ms(when_server.round() as i64),
                        "PositionTicks": pos_ticks,
                        "Command": command,
                        "EmittedAt": format_datetime_ms(emitted_server.round() as i64),
                    }
                }));
            }
            fn ready(&mut self, now_local: f64, base_down: f64, server_now: f64) {
                match self.state {
                    GroupState::Waiting => {
                        self.state = GroupState::Playing;
                        let pos = self.current_ticks(server_now);
                        self.anchor_pos_ticks = pos;
                        self.anchor_when_server = server_now + 250.0;
                        self.anchor_when_server = (self.anchor_when_server - server_now) + server_now;
                        self.emitted = server_now;
                        self.emit_group_update(now_local, base_down, "StateUpdate", json!({ "State": "Playing", "Reason": "Ready" }));
                        self.unpause_sent += 1;
                        self.emit_command(now_local, base_down, "Unpause", self.anchor_when_server, pos, server_now);
                    }
                    GroupState::Playing => {
                        // Server's "client got lost" path: resend the current timeline to this client.
                        self.unpause_sent += 1;
                        self.emit_command(now_local, base_down, "Unpause", self.anchor_when_server, self.anchor_pos_ticks, server_now);
                    }
                    _ => {}
                }
            }
        }

        let identity = Identity { device_id: "dev-self".into(), user_id: "u1".into(), user_name: "leo".into(), session_id: None };
        let mut engine = Engine::new(identity, EngineConfig::default());
        let mut player = Player { position: 5.0, paused: false, loaded: true, buffering: false, rate: 1.0, duration: 200.0 };
        let mut server = Server {
            state: GroupState::Idle,
            anchor_pos_ticks: 0,
            anchor_when_server: 0.0,
            emitted: 0.0,
            drop_first_unpause: true,
            unpause_sent: 0,
            frames: VecDeque::new(),
            frames_emitted: 0,
            reordered: 0,
            duplicated: 0,
            ws_delivered: 0,
            stale_sent: false,
            seq: 0,
        };
        let mut http_queue: Vec<HttpResp> = Vec::new();
        let mut ws_connected_at = f64::INFINITY;
        let mut req_counter = 0u64;
        let mut hard_seeks = 0u32;
        let mut rate_nudges = 0u32;
        let mut last_rate = 1.0f64;
        let mut applied_late_unpause = false;
        let mut created = false;
        let mut drifted_hard = false;
        let mut drifted_rate = false;
        let mut injected = false;
        let mut max_pos_after_stale = 0.0f64;
        let mut now = 0.0f64;

        let mut process = |fx: Vec<Effect>, now: f64, req_counter: &mut u64, server: &mut Server, player: &mut Player, http_queue: &mut Vec<HttpResp>, ws_connected_at: &mut f64, hard_seeks: &mut u32, rate_nudges: &mut u32, last_rate: &mut f64, applied_late_unpause: &mut bool| {
            let mut stack: Vec<Effect> = fx;
            while let Some(eff) = stack.pop() {
                match eff {
                    Effect::WsConnect => {
                        if ws_connected_at.is_infinite() {
                            *ws_connected_at = now + 60.0;
                        }
                    }
                    Effect::WsClose => {}
                    Effect::Player(cmd) => match cmd {
                        PlayerCommand::Load { item_id, position, paused } => {
                            assert_eq!(item_id, ITEM);
                            player.position = position;
                            player.paused = paused;
                            player.loaded = true;
                        }
                        PlayerCommand::Seek { position } => {
                            if (position - player.position).abs() > 0.3 {
                                if position < 40.0 && now > 13_500.0 && now < 22_000.0 { *hard_seeks += 1; }
                            }
                            player.position = position;
                        }
                        PlayerCommand::Play => player.paused = false,
                        PlayerCommand::Pause => player.paused = true,
                        PlayerCommand::SetRate(r) => {
                            if r < 0.99 || r > 1.01 { *rate_nudges += 1; }
                            *last_rate = r;
                            player.rate = r;
                        }
                        PlayerCommand::Stop => { player.loaded = false; }
                    },
                    Effect::Http(req) => {
                        *req_counter += 1;
                        let n = *req_counter;
                        // Symmetric jittered hop so the NTP offset is unbiased.
                        let hop = 48.0 + ((n * 29) % 41) as f64 - 20.0;
                        let base_up = hop;
                        let base_down = hop;
                        let t0 = now;
                        let t1 = t0 + base_up;
                        let server_now = t1 + OFFSET;
                        let proc = 4.0;
                        let t2 = t1 + proc;
                        let t3 = t2 + base_down;
                        let outcome = match &req.kind {
                            HttpKind::UtcTime => {
                                let sample = ClockSample { t0, t1: t1 + OFFSET, t2: t2 + OFFSET, t3 };
                                HttpOutcome { result: Ok(json!({})), status: Some(200), clock_sample: Some(sample) }
                            }
                            HttpKind::GetSessions => HttpOutcome::ok(json!([])),
                            HttpKind::CreateGroup { .. } => {
                                server.state = GroupState::Waiting;
                                HttpOutcome::ok(json!({
                                    "GroupId": GID, "GroupName": "Test", "State": "Waiting",
                                    "Participants": ["leo"], "LastUpdatedAt": format_datetime_ms(server_now as i64)
                                }))
                            }
                            HttpKind::SetNewQueue { queue, start_ticks, .. } => {
                                assert_eq!(queue, &vec![ITEM.to_string()]);
                                server.state = GroupState::Waiting;
                                server.anchor_pos_ticks = *start_ticks;
                                server.anchor_when_server = server_now;
                                server.emit_group_update(now, base_down, "PlayQueue", json!({
                                    "Reason": "NewPlaylist",
                                    "LastUpdate": format_datetime_ms(server_now as i64),
                                    "Playlist": [{ "ItemId": ITEM, "PlaylistItemId": PLAYLIST }],
                                    "PlayingItemIndex": 0,
                                    "StartPositionTicks": *start_ticks,
                                    "IsPlaying": false,
                                    "ShuffleMode": "Sorted",
                                    "RepeatMode": "RepeatNone",
                                }));
                                server.emit_group_update(now, base_down, "StateUpdate", json!({ "State": "Waiting", "Reason": "Play" }));
                                HttpOutcome::ok(Value::Null)
                            }
                            HttpKind::Ready { .. } => {
                                server.ready(now, base_down, server_now);
                                HttpOutcome::ok(Value::Null)
                            }
                            HttpKind::Pause | HttpKind::Unpause | HttpKind::Seek { .. } | HttpKind::LeaveGroup => HttpOutcome::ok(Value::Null),
                            HttpKind::GetGroup { .. } => HttpOutcome::ok(json!({
                                "GroupId": GID, "GroupName": "Test", "State": format_group_state(server.state),
                                "Participants": ["leo"], "LastUpdatedAt": format_datetime_ms(server_now as i64)
                            })),
                            _ => HttpOutcome::ok(Value::Null),
                        };
                        if let HttpKind::Ready { .. } = &req.kind {
                            // Track a late reapplied Unpause when the resync command is in the past.
                        }
                        http_queue.push(HttpResp { at: t3, id: req.id, outcome });
                    }
                }
            }
        };

        fn format_group_state(s: GroupState) -> &'static str {
            match s { GroupState::Idle => "Idle", GroupState::Waiting => "Waiting", GroupState::Paused => "Paused", GroupState::Playing => "Playing" }
        }

        let start_fx = engine.start(now);
        process(start_fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);

        let mut step = 0u32;
        while now <= END {
            now = step as f64 * DT;
            step += 1;
            // We are "playing" the item from before the group starts; creating the group while
            // watching publishes that item as the group queue.
            if !created && now >= 300.0 {
                created = true;
                let fx = engine.user_create_group(now, "Movie night");
                process(fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);
            }
            // Websocket connect.
            if now >= ws_connected_at {
                ws_connected_at = f64::INFINITY;
                let fx = engine.on_ws_connected(now);
                process(fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);
            }
            // Deliver due HTTP responses (sorted by time; duplicated responses are harmless, but
            // we only deliver each once).
            let mut due: Vec<HttpResp> = Vec::new();
            let mut keep: Vec<HttpResp> = Vec::new();
            for r in http_queue.drain(..) {
                if r.at <= now { due.push(r); } else { keep.push(r); }
            }
            http_queue = keep;
            due.sort_by(|a, b| a.at.total_cmp(&b.at));
            for r in due {
                let fx = engine.on_http(now, r.id, r.outcome);
                process(fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);
            }
            // Deliver due websocket frames.
            let mut frames: Vec<Frame> = Vec::new();
            loop {
                let Some(i) = server.frames.iter().position(|f| f.at <= now) else { break };
                frames.push(server.frames.remove(i).unwrap());
            }
            for f in frames {
                server.ws_delivered += 1;
                server.frames_emitted += 1;
                let fx = engine.on_ws_text(now, &f.text);
                // If a fresh Unpause arrived slightly after its When, note that the engine has
                // to compensate by seeking forward.
                if f.text.contains("Unpause") {
                    if let Some(pending) = &engine.pending {
                        if pending.cmd.command == PlaybackCommand::Unpause && pending.execute_at_local < now {
                            applied_late_unpause = true;
                        }
                    }
                }
                process(fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);
            }
            // Stale command replay: an old Pause/Seek from before a newer Unpause must not move us.
            if !server.stale_sent && now >= 11_000.0 && engine.group_state == GroupState::Playing {
                server.stale_sent = true;
                let old = server.emitted - 2_000.0;
                let stale = json!({
                    "MessageType": "SyncPlayCommand",
                    "Data": {
                        "GroupId": GID, "PlaylistItemId": PLAYLIST,
                        "When": format_datetime_ms((now + OFFSET) as i64),
                        "PositionTicks": 50 * 10_000_000i64,
                        "Command": "Seek",
                        "EmittedAt": format_datetime_ms(old as i64),
                    }
                });
                let fx = engine.on_ws_text(now, &stale.to_string());
                process(fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);
            }
            // Advance the decoder: if playing and not paused/buffering it moves at its rate.
            if player.loaded && !player.paused && !player.buffering {
                player.position += DT / 1000.0 * player.rate;
            }
            player.position = player.position.clamp(0.0, player.duration);
            // Inject position errors: a big one (hard seek) and a medium one (rate nudge).
            if !drifted_hard && now >= 14_000.0 {
                drifted_hard = true;
                player.position += 1.5;
            }
            if drifted_hard && !drifted_rate && now >= 17_500.0 {
                drifted_rate = true;
                player.position += 0.18;
            }
            if !injected && now >= 11_000.0 && server.stale_sent {
                injected = true;
            }
            if now > 11_000.0 && now < 13_000.0 {
                max_pos_after_stale = max_pos_after_stale.max(player.position);
            }
            let fx = engine.tick(now, &player.report());
            process(fx, now, &mut req_counter, &mut server, &mut player, &mut http_queue, &mut ws_connected_at, &mut hard_seeks, &mut rate_nudges, &mut last_rate, &mut applied_late_unpause);
        }

        let status = engine.status(now);
        assert!(status.clock_synced, "clock should have synced: {:?}", status);
        assert!((status.offset_ms - OFFSET).abs() < 4.0, "offset {} vs {}", status.offset_ms, OFFSET);
        assert!(status.in_group && status.group_state == GroupState::Playing, "group state {:?}", status);
        assert!(server.unpause_sent >= 2, "first Unpause should have been dropped and re-sent");
        assert!(server.duplicated >= 1 && server.reordered >= 1, "network faults exercised: dup={} reorder={}", server.duplicated, server.reordered);
        assert!(max_pos_after_stale < 35.0, "stale Seek was applied: {}", max_pos_after_stale);
        assert!(hard_seeks >= 1, "large injected drift should trigger a hard seek");
        assert!(rate_nudges >= 1 && last_rate == 1.0, "gentle drift should trigger a rate nudge and return to 1x (nudges={}, last_rate={})", rate_nudges, last_rate);
        assert!(!applied_late_unpause || server.unpause_sent >= 2);
        let expected = ticks_to_secs(server.current_ticks(now + OFFSET));
        let err = (player.position - expected).abs();
        assert!(err < 0.15, "final drift too large: player {:.3} expected {:.3} (diff {:.3}s)", player.position, expected, err);
    }
}

