use chrono::Utc;
use serde::{Deserialize, Serialize};
use tokio::sync::broadcast;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SocietyEvent {
    pub event_id: String,
    pub topic: String, // "citizen", "comms", "bank", "market", "police", "court", "browser"
    pub kind: String,
    pub actor_id: String,
    pub payload: serde_json::Value,
    pub timestamp_ms: i64,
}

#[derive(Clone)]
pub struct EventBus {
    tx: broadcast::Sender<SocietyEvent>,
}

impl EventBus {
    pub fn new(capacity: usize) -> Self {
        let (tx, _) = broadcast::channel(capacity.max(64));
        Self { tx }
    }

    pub fn publish(
        &self,
        topic: impl Into<String>,
        kind: impl Into<String>,
        actor_id: impl Into<String>,
        payload: serde_json::Value,
    ) -> SocietyEvent {
        let ev = SocietyEvent {
            event_id: uuid::Uuid::now_v7().to_string(),
            topic: topic.into(),
            kind: kind.into(),
            actor_id: actor_id.into(),
            payload,
            timestamp_ms: Utc::now().timestamp_millis(),
        };
        let _ = self.tx.send(ev.clone());
        ev
    }

    pub fn subscribe(&self) -> broadcast::Receiver<SocietyEvent> {
        self.tx.subscribe()
    }
}
