use crate::events::EventBus;
use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, RwLock};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrowserSessionInfo {
    pub session_id: String,
    pub citizen_id: String,
    pub current_url: String,
    pub viewport_width: u32,
    pub viewport_height: u32,
    pub human_takeover: bool,
    pub cdp_connected: bool,
    pub frame_seq: u64,
    pub created_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreencastFrame {
    pub session_id: String,
    pub seq: u64,
    pub url: String,
    pub mime_type: String,
    pub data_base64: String,
    pub human_takeover: bool,
    pub timestamp_ms: i64,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BrowserInputEvent {
    Mouse {
        action: String, // "mousePressed" | "mouseReleased" | "mouseMoved"
        x: f64,
        y: f64,
        #[serde(default = "default_btn")]
        button: String,
    },
    Key {
        action: String, // "keyDown" | "keyUp" | "char"
        key: String,
        #[serde(default)]
        text: String,
    },
    Scroll {
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
    },
    Navigate {
        url: String,
    },
}
fn default_btn() -> String {
    "left".into()
}

struct ManagedSession {
    info: BrowserSessionInfo,
    cdp_ws_url: Option<String>,
    frame_tx: broadcast::Sender<ScreencastFrame>,
    input_log: Vec<BrowserInputEvent>,
}

/// Manages isolated Headless Chromium sessions over CDP (Page.startScreencast + Input.dispatch*)
/// with seamless human-in-the-loop takeover and a deterministic fallback renderer when Chrome is absent.
#[derive(Clone)]
pub struct BrowserManager {
    cdp_http_base: String,
    http: reqwest::Client,
    events: EventBus,
    sessions: Arc<RwLock<HashMap<String, ManagedSession>>>,
}

impl BrowserManager {
    pub fn new(cdp_http_base: impl Into<String>, events: EventBus) -> Self {
        Self {
            cdp_http_base: cdp_http_base.into().trim_end_matches('/').to_string(),
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_millis(800))
                .build()
                .unwrap_or_else(|_| reqwest::Client::new()),
            events,
            sessions: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn create_session(
        &self,
        citizen_id: &str,
        initial_url: &str,
        viewport_width: u32,
        viewport_height: u32,
    ) -> Result<BrowserSessionInfo> {
        let session_id = format!("brw-{}", Uuid::now_v7());
        let url = if initial_url.trim().is_empty() {
            "about:blank".to_string()
        } else {
            initial_url.to_string()
        };

        // Attempt to open an isolated target on Headless Chromium CDP (`PUT /json/new?<url>`)
        let cdp_ws_url = self.try_open_cdp_target(&url).await;
        let cdp_connected = cdp_ws_url.is_some();

        let info = BrowserSessionInfo {
            session_id: session_id.clone(),
            citizen_id: citizen_id.to_string(),
            current_url: url.clone(),
            viewport_width: viewport_width.max(320),
            viewport_height: viewport_height.max(240),
            human_takeover: false,
            cdp_connected,
            frame_seq: 1,
            created_at_ms: Utc::now().timestamp_millis(),
        };

        let (frame_tx, _) = broadcast::channel(32);
        let initial_frame = Self::synth_frame(&info, "Session initialized");
        let _ = frame_tx.send(initial_frame);

        if let Some(ref ws_url) = cdp_ws_url {
            self.spawn_cdp_screencast_pump(session_id.clone(), ws_url.clone(), frame_tx.clone());
        }

        self.sessions.write().await.insert(
            session_id.clone(),
            ManagedSession {
                info: info.clone(),
                cdp_ws_url,
                frame_tx,
                input_log: Vec::new(),
            },
        );

        self.events.publish(
            "browser",
            "BROWSER_SESSION_CREATED",
            citizen_id,
            serde_json::to_value(&info).unwrap_or_default(),
        );
        Ok(info)
    }

    async fn try_open_cdp_target(&self, url: &str) -> Option<String> {
        let endpoint = format!("{}/json/new?{}", self.cdp_http_base, url);
        let resp = self.http.put(&endpoint).send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let body: serde_json::Value = resp.json().await.ok()?;
        body["webSocketDebuggerUrl"].as_str().map(|s| s.to_string())
    }

    fn spawn_cdp_screencast_pump(
        &self,
        session_id: String,
        ws_url: String,
        frame_tx: broadcast::Sender<ScreencastFrame>,
    ) {
        let sessions = self.sessions.clone();
        tokio::spawn(async move {
            let Ok((ws, _)) = tokio_tungstenite::connect_async(&ws_url).await else {
                return;
            };
            let (mut write, mut read) = ws.split();
            let enable_page = json!({ "id": 1, "method": "Page.enable" }).to_string();
            let start_cast = json!({
                "id": 2,
                "method": "Page.startScreencast",
                "params": { "format": "jpeg", "quality": 70, "everyNthFrame": 1 }
            })
            .to_string();
            let _ = write.send(tokio_tungstenite::tungstenite::Message::Text(enable_page.into())).await;
            let _ = write.send(tokio_tungstenite::tungstenite::Message::Text(start_cast.into())).await;

            let mut ack_id = 10u64;
            while let Some(Ok(msg)) = read.next().await {
                if let tokio_tungstenite::tungstenite::Message::Text(txt) = msg {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                        if v["method"] == "Page.screencastFrame" {
                            let data = v["params"]["data"].as_str().unwrap_or("").to_string();
                            let cdp_sid = v["params"]["sessionId"].as_i64().unwrap_or(0);
                            ack_id += 1;
                            let ack = json!({
                                "id": ack_id,
                                "method": "Page.screencastFrameAck",
                                "params": { "sessionId": cdp_sid }
                            })
                            .to_string();
                            let _ = write.send(tokio_tungstenite::tungstenite::Message::Text(ack.into())).await;

                            let mut guard = sessions.write().await;
                            if let Some(s) = guard.get_mut(&session_id) {
                                s.info.frame_seq += 1;
                                let frame = ScreencastFrame {
                                    session_id: session_id.clone(),
                                    seq: s.info.frame_seq,
                                    url: s.info.current_url.clone(),
                                    mime_type: "image/jpeg".to_string(),
                                    data_base64: data,
                                    human_takeover: s.info.human_takeover,
                                    timestamp_ms: Utc::now().timestamp_millis(),
                                };
                                let _ = frame_tx.send(frame);
                            } else {
                                break;
                            }
                        }
                    }
                }
            }
        });
    }

    pub async fn list_sessions(&self) -> Vec<BrowserSessionInfo> {
        self.sessions
            .read()
            .await
            .values()
            .map(|s| s.info.clone())
            .collect()
    }

    pub async fn set_takeover(&self, session_id: &str, enabled: bool) -> Result<BrowserSessionInfo> {
        let mut guard = self.sessions.write().await;
        let s = guard
            .get_mut(session_id)
            .ok_or_else(|| anyhow!("Browser session {session_id} not found"))?;
        s.info.human_takeover = enabled;
        s.info.frame_seq += 1;
        let frame = Self::synth_frame(
            &s.info,
            if enabled {
                "HUMAN TAKEOVER ACTIVE"
            } else {
                "AGENT CONTROL RESUMED"
            },
        );
        let _ = s.frame_tx.send(frame);
        let info = s.info.clone();
        self.events.publish(
            "browser",
            "BROWSER_TAKEOVER_CHANGED",
            "SUPERADMIN",
            serde_json::to_value(&info).unwrap_or_default(),
        );
        Ok(info)
    }

    /// Navigate session URL. If `is_human == false` and `human_takeover == true`, returns Locked error!
    pub async fn navigate(
        &self,
        session_id: &str,
        url: &str,
        is_human: bool,
    ) -> Result<BrowserSessionInfo> {
        let mut guard = self.sessions.write().await;
        let s = guard
            .get_mut(session_id)
            .ok_or_else(|| anyhow!("Browser session {session_id} not found"))?;
        if !is_human && s.info.human_takeover {
            return Err(anyhow!(
                "LOCKED: Human takeover is active on session {session_id}; agent navigation paused"
            ));
        }
        s.info.current_url = url.to_string();
        s.info.frame_seq += 1;
        let ws_opt = s.cdp_ws_url.clone();
        let frame = Self::synth_frame(&s.info, &format!("Navigated to {url}"));
        let _ = s.frame_tx.send(frame);
        let info = s.info.clone();
        drop(guard);

        if let Some(ws_url) = ws_opt {
            let _ = Self::send_cdp_oneshot(
                &ws_url,
                "Page.navigate",
                json!({ "url": url }),
            )
            .await;
        }
        Ok(info)
    }

    /// Dispatch live human interactive mouse/keyboard/scroll/navigate input to CDP session.
    pub async fn dispatch_input(
        &self,
        session_id: &str,
        ev: BrowserInputEvent,
    ) -> Result<ScreencastFrame> {
        let (ws_opt, frame) = {
            let mut guard = self.sessions.write().await;
            let s = guard
                .get_mut(session_id)
                .ok_or_else(|| anyhow!("Browser session {session_id} not found"))?;
            let note = match &ev {
                BrowserInputEvent::Mouse { action, x, y, .. } => {
                    format!("Input mouse {action} ({x:.0}, {y:.0})")
                }
                BrowserInputEvent::Key { action, key, .. } => {
                    format!("Input key {action} '{key}'")
                }
                BrowserInputEvent::Scroll { delta_y, .. } => {
                    format!("Input scroll dy={delta_y:.0}")
                }
                BrowserInputEvent::Navigate { url } => {
                    s.info.current_url = url.clone();
                    format!("Human navigated to {url}")
                }
            };
            s.input_log.push(ev.clone());
            s.info.frame_seq += 1;
            let f = Self::synth_frame(&s.info, &note);
            let _ = s.frame_tx.send(f.clone());
            (s.cdp_ws_url.clone(), f)
        };

        if let Some(ws_url) = ws_opt {
            match ev {
                BrowserInputEvent::Mouse {
                    action,
                    x,
                    y,
                    button,
                } => {
                    let _ = Self::send_cdp_oneshot(
                        &ws_url,
                        "Input.dispatchMouseEvent",
                        json!({ "type": action, "x": x, "y": y, "button": button, "clickCount": 1 }),
                    )
                    .await;
                }
                BrowserInputEvent::Key { action, key, text } => {
                    let _ = Self::send_cdp_oneshot(
                        &ws_url,
                        "Input.dispatchKeyEvent",
                        json!({ "type": action, "key": key, "text": text }),
                    )
                    .await;
                }
                BrowserInputEvent::Scroll {
                    x,
                    y,
                    delta_x,
                    delta_y,
                } => {
                    let _ = Self::send_cdp_oneshot(
                        &ws_url,
                        "Input.dispatchMouseEvent",
                        json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": delta_x, "deltaY": delta_y }),
                    )
                    .await;
                }
                BrowserInputEvent::Navigate { url } => {
                    let _ = Self::send_cdp_oneshot(&ws_url, "Page.navigate", json!({ "url": url }))
                        .await;
                }
            }
        }
        Ok(frame)
    }

    pub async fn subscribe_frames(
        &self,
        session_id: &str,
    ) -> Result<(ScreencastFrame, broadcast::Receiver<ScreencastFrame>)> {
        let guard = self.sessions.read().await;
        let s = guard
            .get(session_id)
            .ok_or_else(|| anyhow!("Browser session {session_id} not found"))?;
        let current = Self::synth_frame(&s.info, "Live stream attached");
        Ok((current, s.frame_tx.subscribe()))
    }

    pub async fn close_session(&self, session_id: &str) -> Result<bool> {
        let removed = self.sessions.write().await.remove(session_id).is_some();
        if removed {
            self.events.publish(
                "browser",
                "BROWSER_SESSION_CLOSED",
                "SYSTEM",
                json!({ "session_id": session_id }),
            );
        }
        Ok(removed)
    }

    async fn send_cdp_oneshot(ws_url: &str, method: &str, params: serde_json::Value) -> Result<()> {
        let (mut ws, _) = tokio_tungstenite::connect_async(ws_url).await?;
        let cmd = json!({ "id": 99, "method": method, "params": params }).to_string();
        ws.send(tokio_tungstenite::tungstenite::Message::Text(cmd.into()))
            .await?;
        Ok(())
    }

    /// Generates a crisp SVG status frame when Chromium is offline or between CDP frames
    /// so `zahl-fe` `<canvas>` / `<img>` always renders fluid real-time session state.
    fn synth_frame(info: &BrowserSessionInfo, status_note: &str) -> ScreencastFrame {
        let badge = if info.human_takeover {
            "#ef4444"
        } else {
            "#10b981"
        };
        let mode_label = if info.human_takeover {
            "HUMAN TAKEOVER"
        } else {
            "AGENT ACTIVE"
        };
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">
  <rect width="100%" height="100%" fill="#0b1020"/>
  <rect x="0" y="0" width="{w}" height="44" fill="#131a30"/>
  <circle cx="20" cy="22" r="6" fill="{badge}"/>
  <text x="36" y="27" fill="#e2e8f0" font-family="monospace" font-size="14">{mode_label} | {url}</text>
  <text x="24" y="96" fill="#94a3b8" font-family="monospace" font-size="15">Citizen: {cid} | Session: {sid} | Frame #{seq}</text>
  <text x="24" y="132" fill="#38bdf8" font-family="monospace" font-size="14">{note}</text>
</svg>"##,
            w = info.viewport_width,
            h = info.viewport_height,
            badge = badge,
            mode_label = mode_label,
            url = info.current_url.replace('<', "&lt;"),
            cid = info.citizen_id,
            sid = info.session_id,
            seq = info.frame_seq,
            note = status_note.replace('<', "&lt;"),
        );
        ScreencastFrame {
            session_id: info.session_id.clone(),
            seq: info.frame_seq,
            url: info.current_url.clone(),
            mime_type: "image/svg+xml".to_string(),
            data_base64: STANDARD.encode(svg.as_bytes()),
            human_takeover: info.human_takeover,
            timestamp_ms: Utc::now().timestamp_millis(),
        }
    }
}
