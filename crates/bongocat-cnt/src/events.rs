use std::sync::Arc;

use crate::buddy::{BuddyReaction, BuddyStatus, PeerInfo, RelationshipSnapshot};
use crate::stats::StatsSummary;

/// In-memory events pushed from `bongocat-cnt` background threads to the host UI/overlay.
#[derive(Debug, Clone)]
pub enum CntEvent {
    StatsToday(StatsSummary),
    BuddyStatus(BuddyStatus),
    BuddyPeers(Vec<PeerInfo>),
    BuddyRelationship(RelationshipSnapshot),
    BuddyError(String),
    BuddyReaction(BuddyReaction),
}

pub type CntEventSink = Arc<dyn Fn(CntEvent) + Send + Sync>;

pub fn noop_sink() -> CntEventSink {
    Arc::new(|_| {})
}
