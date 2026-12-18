//! Watch Together headless harness: 3 simulated players driving the real engine + real Jellyfin
//! transport (HTTP + websocket) against scripts/dev-jellyfin.py. No decoding or audio.
//!
//! Usage: watch_harness [url] [--log path] [--buffer-ms ms]
//! Logs every request, correction, group state transition and status-label change.

use splice_core::api::Session;
use splice_core::watch_together::{
    net, now_ms, Effect, Engine, EngineConfig, HttpRequest, Identity, PlayerCommand,
    PlayerReport, Status, SyncHealth, WatchEvent,
};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

struct Client {
    name: String,
    engine: Engine,
    session: Session,
    ws: Option<net::WsConnection>,
    ws_connected: bool,
    player: Player,
    last_tick: f64,
    last_label: String,
    label_changes: Vec<(f64, String)>,
    requests: Vec<(f64, String)>,
    corrections: Vec<(f64, String, f64)>,
    /// Logged engine toast events: (elapsed seconds, kind, label).
    toasts: Vec<(f64, String, String)>,
}

#[derive(Clone)]
struct Player {
    item_id: String,
    position: f64,
    duration: f64,
    paused: bool,
    loaded: bool,
    buffering: bool,
    buffering_until: f64,
    rate: f64,
    buffer_ms: f64,
}

impl Player {
    fn report(&self) -> PlayerReport {
        PlayerReport {
            item_id: Some(self.item_id.clone()),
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

fn health_word(h: SyncHealth) -> &'static str {
    match h {
        SyncHealth::Idle => "Not in a group",
        SyncHealth::Connecting => "Connecting",
        SyncHealth::Synced => "In sync",
        SyncHealth::Adjusting => "Adjusting",
        SyncHealth::Recovering => "Recovering",
        SyncHealth::Degraded => "Degraded",
    }
}

fn label(st: &Status) -> String {
    if !st.in_group {
        return if st.health == SyncHealth::Connecting { "Connecting…".into() } else { "Watch Together".into() };
    }
    if !st.label.text.is_empty() { return st.label.text.clone(); }
    let _ = health_word(st.health);
    "Watching together".into()
}

fn log_line(file: &mut Option<File>, lines: &mut Vec<String>, t: f64, text: String) {
    let line = format!("[{t:7.2}] {text}");
    lines.push(line.clone());
    if let Some(f) = file.as_mut() {
        let _ = writeln!(f, "{line}");
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut url = "http://127.0.0.1:18097".to_string();
    let mut log_path: Option<String> = None;
    let mut buffer_ms = 600.0f64;
    let mut long_buffer_ms = 2_600.0f64;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--log" => log_path = args.next(),
            "--buffer-ms" => buffer_ms = args.next().and_then(|v| v.parse().ok()).unwrap_or(600.0),
            "--long-buffer-ms" => long_buffer_ms = args.next().and_then(|v| v.parse().ok()).unwrap_or(2_600.0),
            other if other.starts_with("http") => url = other.to_string(),
            _ => {}
        }
    }
    let mut file = log_path.as_ref().and_then(|p| File::create(p).ok());
    let mut lines: Vec<String> = Vec::new();
    let (tx, rx): (std::sync::mpsc::Sender<(usize, net::WsEvent)>, Receiver<(usize, net::WsEvent)>) = channel();

    let users = [("leo", "dev-token", "u1", "c1"), ("sam", "sam-token", "u2", "c2"), ("riley", "riley-token", "u3", "c3")];
    let mut clients: Vec<Client> = Vec::new();
    for (idx, (user, token, uid, dev)) in users.iter().enumerate() {
        let session = Session {
            server: url.clone(),
            server_name: "dev".into(),
            device_id: (*dev).into(),
            token: Some((*token).into()),
            user_id: (*uid).into(),
            user_name: (*user).into(),
            auto_play: true,
        };
        let identity = Identity { device_id: (*dev).into(), user_id: (*uid).into(), user_name: (*user).into(), session_id: None };
        let mut engine = Engine::new(identity, EngineConfig::default());
        let start_fx = engine.start(now_ms());
        let mut client = Client {
            name: (*user).into(),
            engine,
            session,
            ws: None,
            ws_connected: false,
            player: Player { item_id: "m1".into(), position: 10.0, duration: 300.0, paused: false, loaded: true, buffering: false, buffering_until: 0.0, rate: 1.0, buffer_ms },
            last_tick: now_ms(),
            last_label: String::new(),
            label_changes: Vec::new(),
            requests: Vec::new(),
            corrections: Vec::new(),
            toasts: Vec::new(),
        };
        // process start effect (WsConnect) synchronously below
        let now = now_ms();
        let mut stack = start_fx;
        while let Some(eff) = stack.pop() {
            match eff {
                Effect::WsConnect => {
                    let tx2 = tx.clone();
                    let cidx = idx;
                    client.ws = Some(net::spawn_ws(&net::ws_url(&client.session), &splice_core::api::auth(&client.session.device_id, client.session.token.as_deref()), move |ev| { let _ = tx2.send((cidx, ev)); }));
                    client.ws_connected = false;
                }
                Effect::Http(req) => {
                    let outcome = net::execute_http(&client.session, &req);
                    let fx = client.engine.on_http(now, req.id, outcome);
                    client.requests.push((now, req.path.clone()));
                    stack.extend(fx);
                }
                Effect::Player(cmd) => apply_player(&mut client, cmd, now, &mut lines, &mut file),
                Effect::WsClose => { if let Some(ws) = client.ws.take() { ws.close(); } }
            }
        }
        clients.push(client);
    }

    let start = now_ms();
    let mut created = false;
    let mut joined = [false, false, false];
    let mut group_id = String::new();
    let mut paused_once = false;
    let mut unpaused_once = false;
    let mut seeked_once = false;
    let mut buffered_once = false;
    let mut dropped_once = false;
    let mut reconnected = false;
    let mut left_once = [false, false, false];
    let mut logged_state: Vec<String> = Vec::new();
    let mut done = false;
    let mut next_tick = now_ms();
    let mut glitches = [(12.0f64, 0usize, 0.55f64, false); 5];
    glitches[1].0 = 24.0; glitches[1].1 = 1;
    glitches[2].0 = 36.0; glitches[2].1 = 2;
    glitches[3].0 = 48.0; glitches[3].1 = 0;
    glitches[4].0 = 60.0; glitches[4].1 = 1;

    while !done {
        let now = now_ms();
        if now < next_tick {
            std::thread::sleep(Duration::from_millis(4));
            continue;
        }
        next_tick = now + 10.0;
        let elapsed_s = (now - start) / 1000.0;
        if elapsed_s > 98.0 { done = true; }

        if !created && elapsed_s >= 1.0 {
            created = true;
            let fx = clients[0].engine.user_create_group(now, "Watch party");
            handle_fx(&mut clients[0], 0, fx, now, &mut lines, &mut file);
        }
        if created && group_id.is_empty() {
            if let Some(g) = clients[0].engine.group_id() { group_id = g.to_string(); }
        }
        if !joined[1] && !group_id.is_empty() && elapsed_s >= 2.2 {
            joined[1] = true;
            let fx = clients[1].engine.user_join_group(now, &group_id);
            handle_fx(&mut clients[1], 1, fx, now, &mut lines, &mut file);
        }
        if !joined[2] && !group_id.is_empty() && elapsed_s >= 3.4 {
            joined[2] = true;
            let fx = clients[2].engine.user_join_group(now, &group_id);
            handle_fx(&mut clients[2], 2, fx, now, &mut lines, &mut file);
        }
        // Steady playback: 8..68 (60 s).
        if !paused_once && elapsed_s >= 68.0 {
            paused_once = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT pause".into());
            let fx = clients[0].engine.user_pause(now);
            handle_fx(&mut clients[0], 0, fx, now, &mut lines, &mut file);
        }
        if paused_once && !unpaused_once && elapsed_s >= 71.0 {
            unpaused_once = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT unpause".into());
            let fx = clients[0].engine.user_unpause(now);
            handle_fx(&mut clients[0], 0, fx, now, &mut lines, &mut file);
        }
        if unpaused_once && !seeked_once && elapsed_s >= 74.0 {
            seeked_once = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT seek 120s".into());
            let fx = clients[0].engine.user_seek(now, 120.0);
            handle_fx(&mut clients[0], 0, fx, now, &mut lines, &mut file);
        }
        // A sustained (2.6 s) buffer on client 1: engines only report after 1 s debounce and
        // remote toasts wait another 1 s before showing, so this exercises exactly one toast.
        if seeked_once && !buffered_once && elapsed_s >= 76.5 {
            buffered_once = true;
            log_line(&mut file, &mut lines, elapsed_s, format!("SCRIPT buffer c1 {:.0}ms", long_buffer_ms));
            clients[0].player.buffering = true;
            clients[0].player.buffering_until = now + long_buffer_ms;
        }
        // Drop client 2's websocket at 80 s and reconnect at 84 s.
        if seeked_once && !dropped_once && elapsed_s >= 80.0 {
            dropped_once = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT drop ws c3".into());
            if let Some(ws) = clients[2].ws.take() { ws.close(); }
            clients[2].ws_connected = false;
            let fx = clients[2].engine.on_ws_disconnected(now, Some("harness drop".into()));
            handle_fx(&mut clients[2], 2, fx, now, &mut lines, &mut file);
        }
        if dropped_once && !reconnected && elapsed_s >= 84.0 {
            reconnected = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT reconnect ws c3".into());
            let tx2 = tx.clone();
            let c = &mut clients[2];
            c.ws = Some(net::spawn_ws(&net::ws_url(&c.session), &splice_core::api::auth(&c.session.device_id, c.session.token.as_deref()), move |ev| { let _ = tx2.send((2, ev)); }));
        }
        if reconnected && !left_once[1] && elapsed_s >= 90.0 {
            left_once[1] = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT leave c2".into());
            let fx = clients[1].engine.user_leave_group(now);
            handle_fx(&mut clients[1], 1, fx, now, &mut lines, &mut file);
        }
        if left_once[1] && !left_once[2] && elapsed_s >= 92.0 {
            left_once[2] = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT leave c3".into());
            let fx = clients[2].engine.user_leave_group(now);
            handle_fx(&mut clients[2], 2, fx, now, &mut lines, &mut file);
        }
        if left_once[2] && !left_once[0] && elapsed_s >= 94.0 {
            left_once[0] = true;
            log_line(&mut file, &mut lines, elapsed_s, "SCRIPT last leave c1".into());
            let fx = clients[0].engine.user_leave_group(now);
            handle_fx(&mut clients[0], 0, fx, now, &mut lines, &mut file);
        }

        // Deliver websocket events.
        while let Ok((idx, ev)) = rx.try_recv() {
            let now = now_ms();
            let fx = match ev {
                net::WsEvent::Connected => {
                    clients[idx].ws_connected = true;
                    log_line(&mut file, &mut lines, (now - start) / 1000.0, format!("WS connected {}", clients[idx].name));
                    clients[idx].engine.on_ws_connected(now)
                }
                net::WsEvent::Text(text) => {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) {
                        let ty = v.get("MessageType").and_then(|x| x.as_str()).unwrap_or("");
                        let d = v.get("Data").cloned().unwrap_or(serde_json::Value::Null);
                        if ty == "SyncPlayGroupUpdate" {
                            log_line(&mut file, &mut lines, (now - start) / 1000.0, format!("WS {} group {} {:?} state={:?}", clients[idx].name, d.get("Type").and_then(|x| x.as_str()).unwrap_or("?"), d.get("Data"), clients[idx].engine.status(now).group_state));
                        } else if ty == "SyncPlayCommand" {
                            log_line(&mut file, &mut lines, (now - start) / 1000.0, format!("WS {} cmd {} when={} pos={}", clients[idx].name, d.get("Command").and_then(|x| x.as_str()).unwrap_or("?"), d.get("When").and_then(|x| x.as_str()).unwrap_or("?"), d.get("PositionTicks").and_then(|x| x.as_i64()).unwrap_or(0)));
                        }
                    }
                    clients[idx].engine.on_ws_text(now, &text)
                }
                net::WsEvent::Disconnected(reason) => {
                    clients[idx].ws_connected = false;
                    log_line(&mut file, &mut lines, (now - start) / 1000.0, format!("WS disconnected {} ({reason})", clients[idx].name));
                    clients[idx].engine.on_ws_disconnected(now, Some(reason))
                }
            };
            handle_fx(&mut clients[idx], idx, fx, now, &mut lines, &mut file);
        }

        // Periodic decoder position glitch (one client jumps ahead ~0.55 s, like a real playhead glitch).
        for g in glitches.iter_mut() {
            if !g.3 && elapsed_s >= g.0 {
                g.3 = true;
                clients[g.1].player.position += g.2;
                log_line(&mut file, &mut lines, elapsed_s, format!("GLITCH {} +{:.2}s", clients[g.1].name, g.2));
            }
        }
        // Tick each client.
        let now = now_ms();
        for idx in 0..clients.len() {
            let dt = (now - clients[idx].last_tick).max(0.0);
            clients[idx].last_tick = now;
            if clients[idx].player.buffering && now >= clients[idx].player.buffering_until {
                clients[idx].player.buffering = false;
            }
            if clients[idx].player.loaded && !clients[idx].player.paused && !clients[idx].player.buffering {
                // Slight per-device clock difference + periodic decoder position glitches exercise
                // the drift correction loop like real mpv clocks do.
                let factor = [1.001, 0.999, 1.0][idx];
                clients[idx].player.position += dt / 1000.0 * clients[idx].player.rate * factor;
                clients[idx].player.position = clients[idx].player.position.clamp(0.0, clients[idx].player.duration);
            }
            let report = clients[idx].player.report();
            let fx = clients[idx].engine.tick(now, &report);
            handle_fx(&mut clients[idx], idx, fx, now, &mut lines, &mut file);
            let st = clients[idx].engine.status(now);
            let lbl = label(&st);
            if lbl != clients[idx].last_label {
                let ts = (now - start) / 1000.0;
                log_line(&mut file, &mut lines, ts, format!("LABEL {} {} -> {}", clients[idx].name, clients[idx].last_label, lbl));
                clients[idx].label_changes.push((ts, lbl.clone()));
                clients[idx].last_label = lbl;
            }
            // Log group state changes as observed by each client (dedup globally by key).
            let state_key = format!("{}:{}:{:?}", clients[idx].name, st.group_id.clone().unwrap_or_default(), st.group_state);
            if !logged_state.contains(&state_key) && st.in_group {
                logged_state.push(state_key);
                log_line(&mut file, &mut lines, (now - start) / 1000.0, format!("STATE {} group_state={:?} health={:?} buffering={}", clients[idx].name, st.group_state, st.health, st.buffering));
            }
            drain_toasts(&mut clients[idx], (now - start) / 1000.0, &mut lines, &mut file);
        }
    }

    // Fetch server log from the dev fixture.
    let server_log = {
        let req = HttpRequest { id: 1, kind: splice_core::watch_together::HttpKind::ListGroups, method: "GET".into(), path: "/__watch/log".into(), body: None };
        match net::execute_http(&clients[0].session, &req).result {
            Ok(v) => v,
            Err(_) => serde_json::Value::Null,
        }
    };

    let steady = (8.0, 68.0);
    let steady_len_min = (steady.1 - steady.0) / 60.0;
    let total_len_min = 96.0 / 60.0;
    let mut req_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut steady_req_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut corrections_steady = 0usize;
    let mut corrections_total = 0usize;
    let mut label_flips_steady = 0usize;
    let mut label_flips_total = 0usize;
    for c in &clients {
        for (t, path) in &c.requests {
            let ts = (t - start) / 1000.0;
            let key = path.split('?').next().unwrap_or(path).to_string();
            *req_counts.entry(key.clone()).or_default() += 1;
            if ts >= steady.0 && ts <= steady.1 { *steady_req_counts.entry(key).or_default() += 1; }
            log_line(&mut file, &mut lines, ts, format!("REQ {} POST/GET {}", c.name, path));
        }
        for (t, kind, size) in &c.corrections {
            corrections_total += 1;
            let ts = (*t - start) / 1000.0;
            if ts >= steady.0 && ts <= steady.1 { corrections_steady += 1; }
            log_line(&mut file, &mut lines, ts, format!("CORRECTION {} {} {:.0}ms", c.name, kind, size));
        }
        for (t, _lbl) in &c.label_changes {
            label_flips_total += 1;
            if *t >= steady.0 && *t <= steady.1 { label_flips_steady += 1; }
        }
    }
    // Server log events in steady window / total.
    let events = server_log.get("events").and_then(|v| v.as_array()).cloned().unwrap_or_default();
    let t0 = start; // not same epoch as server but both wall-ish? our now_ms is monotonic, server log epoch; use duration positions instead.
    let _ = t0;
    // Server events have epoch ms; align by the server's first event after reset? Simpler: count
    // events that happened during the whole run and report per minute using the total runtime;
    // for steady server transitions, use the fixture's own event timestamps relative to the
    // latest run start: the harness notes reset? We started a fresh fixture, so its first event
    // is created around script t=1s. Find first event t and offset.
    let first_event_t = events.first().and_then(|e| e.get("t")).and_then(|v| v.as_f64()).unwrap_or(0.0);
    let mut server_state_events_total = 0usize;
    let mut server_state_events_steady = 0usize;
    let mut server_cmds: BTreeMap<String, usize> = BTreeMap::new();
    let mut server_cmds_steady: BTreeMap<String, usize> = BTreeMap::new();
    let mut server_requests: BTreeMap<String, usize> = BTreeMap::new();
    let mut server_requests_steady: BTreeMap<String, usize> = BTreeMap::new();
    for e in &events {
        let et = e.get("t").and_then(|v| v.as_f64()).unwrap_or(0.0);
        let rel = (et - first_event_t) / 1000.0 + 1.0; // create happened at t=1s
        let kind = e.get("kind").and_then(|v| v.as_str()).unwrap_or("");
        let in_steady = rel >= steady.0 && rel <= steady.1;
        if kind == "state" {
            server_state_events_total += 1;
            if in_steady { server_state_events_steady += 1; }
            log_line(&mut file, &mut lines, rel, format!("SERVER state {:?} -> {:?} ({})", e.get("prev"), e.get("state"), e.get("reason").and_then(|v| v.as_str()).unwrap_or("")));
        } else if kind == "command" {
            let cmd = e.get("command").and_then(|v| v.as_str()).unwrap_or("?").to_string();
            *server_cmds.entry(cmd.clone()).or_default() += 1;
            if in_steady { *server_cmds_steady.entry(cmd).or_default() += 1; }
        } else if matches!(kind, "request_pause" | "request_unpause" | "request_seek" | "buffering" | "ready" | "request_queue" | "join" | "create" | "leave") {
            *server_requests.entry(kind.to_string()).or_default() += 1;
            if in_steady { *server_requests_steady.entry(kind.to_string()).or_default() += 1; }
            log_line(&mut file, &mut lines, rel, format!("SERVER {} group={:?} session={:?} state={:?}", kind, e.get("group"), e.get("session"), e.get("state")));
        }
    }
    // Also count client-observed state changes in log lines? Use server state events + engine label flips.
    println!("=== Watch Together harness summary ===");
    println!("steady window {:.0}s..{:.0}s ({:.2} min), total {:.0}s ({:.2} min)", steady.0, steady.1, steady_len_min, 96.0, total_len_min);
    println!("status label flips: steady {} ({:.1}/min), total {} ({:.1}/min)", label_flips_steady, label_flips_steady as f64 / steady_len_min, label_flips_total, label_flips_total as f64 / total_len_min);
    println!("server group state transitions: steady {} ({:.1}/min), total {} ({:.1}/min)", server_state_events_steady, server_state_events_steady as f64 / steady_len_min, server_state_events_total, server_state_events_total as f64 / total_len_min);
    println!("client corrections: steady {} ({:.1}/min), total {} ({:.1}/min)", corrections_steady, corrections_steady as f64 / steady_len_min, corrections_total, corrections_total as f64 / total_len_min);
    println!("client HTTP requests total: {:?}", req_counts);
    println!("client HTTP requests steady: {:?}", steady_req_counts);
    println!("server state-changing requests total: {:?}", server_requests);
    println!("server state-changing requests steady: {:?}", server_requests_steady);
    println!("server scheduled commands total: {:?}", server_cmds);
    println!("server scheduled commands steady: {:?}", server_cmds_steady);
    // Toast checks: remote actions by phase, and failures kept separate.
    let count = |c: &Client, kind: &str, lo: f64, hi: f64| -> usize {
        c.toasts.iter().filter(|(t, k, _)| k == kind && *t >= lo && *t < hi).count()
    };
    for c in &clients {
        let failures = c.toasts.iter().filter(|(_, k, _)| k == "failure").count();
        let action_total = c.toasts.iter().filter(|(_, k, _)| k != "failure").count();
        let join = c.toasts.iter().filter(|(t, k, _)| k != "failure" && *t < 8.0).count();
        let steady_n = c.toasts.iter().filter(|(t, k, _)| k != "failure" && *t >= steady.0 && *t <= steady.1).count();
        println!("toasts {}: join={} steady={} pause={} resume={} buffer={} action_total={} failures={}",
            c.name, join, steady_n, count(c, "paused", 67.5, 70.5), count(c, "resumed", 70.5, 73.5),
            count(c, "buffering", 76.4, 80.0), action_total, failures);
        for (t, k, label) in &c.toasts {
            println!("  toast {} at {:.2}s: {} — {}", c.name, t, k, label);
        }
    }
    // Final group state.
    let last_status = clients[0].engine.status(now_ms());
    println!("final c1 status: in_group={} state={:?} health={:?} err={:?}", last_status.in_group, last_status.group_state, last_status.health, last_status.error);
    println!("log lines: {} (full log: {})", lines.len(), log_path.as_deref().unwrap_or("not saved"));
    for l in lines.iter().take(0) { println!("{l}"); }
}

fn drain_toasts(client: &mut Client, elapsed_s: f64, lines: &mut Vec<String>, file: &mut Option<File>) {
    for ev in client.engine.drain_events() {
        match ev {
            WatchEvent::Paused { who } => {
                let label = who.map(|n| format!("{n} paused")).unwrap_or_else(|| "Paused".into());
                log_line(file, lines, elapsed_s, format!("TOAST {} paused {label}", client.name));
                client.toasts.push((elapsed_s, "paused".into(), label));
            }
            WatchEvent::Resumed { who } => {
                let label = who.map(|n| format!("{n} resumed")).unwrap_or_else(|| "Resumed".into());
                log_line(file, lines, elapsed_s, format!("TOAST {} resumed {label}", client.name));
                client.toasts.push((elapsed_s, "resumed".into(), label));
            }
            WatchEvent::Buffering { who } => {
                let label = who.map(|n| format!("{n} is buffering…")).unwrap_or_else(|| "Someone is buffering…".into());
                log_line(file, lines, elapsed_s, format!("TOAST {} buffering {label}", client.name));
                client.toasts.push((elapsed_s, "buffering".into(), label));
            }
            WatchEvent::BufferingEnded => {
                log_line(file, lines, elapsed_s, format!("TOAST_END {} buffering", client.name));
            }
            WatchEvent::Failure(message) => {
                log_line(file, lines, elapsed_s, format!("TOAST {} failure {message}", client.name));
                client.toasts.push((elapsed_s, "failure".into(), message));
            }
        }
    }
}

fn handle_fx(client: &mut Client, _idx: usize, fx: Vec<Effect>, now: f64, lines: &mut Vec<String>, file: &mut Option<File>) {
    let mut stack = fx;
    while let Some(eff) = stack.pop() {
        match eff {
            Effect::Http(req) => {
                let path = req.path.clone();
                let kind = format!("{:?}", req.kind);
                let outcome = net::execute_http(&client.session, &req);
                client.requests.push((now, path.clone()));
                let tsec = (now - client.last_tick) / 1000.0;
                let _ = tsec;
                let fx2 = client.engine.on_http(now, req.id, outcome);
                if path.contains("/SyncPlay/") || path.contains("/GetUtcTime") || path.contains("/Sessions") {
                    if !path.contains("/Message") && path != "/Sessions" {
                        // Requests are logged with absolute times relative to script later.
                    }
                    let _ = kind;
                }
                stack.extend(fx2);
            }
            Effect::Player(cmd) => apply_player(client, cmd, now, lines, file),
            Effect::WsConnect => {
                // Normally auto-spawned on reconnect; handled by caller timer for simplicity.
            }
            Effect::WsClose => {
                if let Some(ws) = client.ws.take() { ws.close(); }
            }
        }
    }
}

fn apply_player(client: &mut Client, cmd: PlayerCommand, now: f64, lines: &mut Vec<String>, file: &mut Option<File>) {
    let _ = lines;
    let _ = file;
    match cmd {
        PlayerCommand::Pause => client.player.paused = true,
        PlayerCommand::Play => client.player.paused = false,
        PlayerCommand::Seek { position } => {
            let delta = (position - client.player.position) * 1000.0;
            client.corrections.push((now, "seek".into(), delta));
            client.player.position = position;
            if client.player.buffer_ms > 0.0 {
                client.player.buffering = true;
                client.player.buffering_until = now + client.player.buffer_ms;
            }
        }
        PlayerCommand::SetRate(rate) => {
            if (rate - client.player.rate).abs() > 0.0005 {
                client.corrections.push((now, format!("rate {:.3}", rate), 0.0));
            }
            client.player.rate = rate;
        }
        PlayerCommand::Load { item_id, position, paused } => {
            client.player.item_id = item_id;
            client.player.position = position;
            client.player.paused = paused;
            client.player.loaded = true;
        }
        PlayerCommand::Stop => client.player.loaded = false,
    }
}
