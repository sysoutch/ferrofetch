//! The total download speed for the tray's tooltip, kept from the same engine events the
//! window gets (progress ticks and link changes), so no snapshot is needed per second.

use std::collections::HashMap;

use ferrofetch_shared::view::format;
use ferrofetch_shared::{EngineEvent, Language, LinkId, LinkInfo, LinkState};

/// The app's name: the tooltip while nothing is downloading, and its first part otherwise.
pub const APP_NAME: &str = "Ferrofetch";
/// Between the name and the speed in the tooltip.
const TOOLTIP_SEPARATOR: &str = " – ";

/// The speed of every link that is downloading now.
#[derive(Debug, Default)]
pub struct SpeedTally {
    downloading: HashMap<LinkId, u64>,
}

impl SpeedTally {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts again from a full list (the first snapshot, or one after missed events).
    pub fn reset_from(&mut self, links: &[LinkInfo]) {
        self.downloading.clear();
        for link in links {
            self.upsert(link);
        }
    }

    pub fn apply(&mut self, event: &EngineEvent) {
        match event {
            EngineEvent::Progress(ticks) => {
                for tick in ticks {
                    self.downloading.insert(tick.id, tick.speed_bps);
                }
            }
            EngineEvent::LinksUpserted(links) => links.iter().for_each(|l| self.upsert(l)),
            EngineEvent::Removed { links, .. } => {
                for id in links {
                    self.downloading.remove(id);
                }
            }
            _ => {}
        }
    }

    pub fn total_bps(&self) -> u64 {
        self.downloading
            .values()
            .fold(0, |sum, bps| sum.saturating_add(*bps))
    }

    fn upsert(&mut self, link: &LinkInfo) {
        if link.state == LinkState::Downloading {
            self.downloading.insert(link.id, link.speed_bps);
        } else {
            self.downloading.remove(&link.id);
        }
    }

    /// How many links are transferring (for whether Stop does anything).
    pub fn transfers(&self) -> usize {
        self.downloading.len()
    }
}

/// The tooltip: the app's name, and the total speed while anything moves.
pub fn tooltip(total_bps: u64, language: Language) -> String {
    if total_bps == 0 {
        return APP_NAME.to_string();
    }
    format!(
        "{APP_NAME}{TOOLTIP_SEPARATOR}{}",
        format::speed(total_bps, language)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrofetch_shared::{Availability, PackageId, Priority, ProgressTick};

    const KIB: u64 = 1024;
    const MIB: u64 = KIB * KIB;

    fn link(id: u64, state: LinkState, speed_bps: u64) -> LinkInfo {
        LinkInfo {
            id: LinkId(id),
            package_id: PackageId(1),
            url: "http://a.test/x".into(),
            name: "x".into(),
            host: "a.test".into(),
            size: None,
            state,
            availability: Availability::Online,
            enabled: true,
            priority: Priority::Default,
            resumable: None,
            checksum: None,
            bytes_loaded: 0,
            speed_bps,
            eta_secs: None,
            connections: 0,
            added_at: 0,
            finished_at: None,
            comment: String::new(),
            pending_intake: None,
            scan_progress: None,
        }
    }

    fn tick(id: u64, speed_bps: u64) -> ProgressTick {
        ProgressTick {
            id: LinkId(id),
            bytes_loaded: 0,
            speed_bps,
            eta_secs: None,
            connections: 1,
        }
    }

    #[test]
    fn the_total_follows_ticks_and_link_changes() {
        let mut tally = SpeedTally::new();
        tally.reset_from(&[
            link(1, LinkState::Downloading, MIB),
            link(2, LinkState::Queued, 0),
        ]);
        assert_eq!(tally.total_bps(), MIB);
        tally.apply(&EngineEvent::Progress(vec![tick(1, 2 * MIB), tick(2, MIB)]));
        assert_eq!(tally.total_bps(), 3 * MIB);
        assert_eq!(tally.transfers(), 2);
        // A finished link no longer counts.
        tally.apply(&EngineEvent::LinksUpserted(vec![link(
            1,
            LinkState::Finished,
            0,
        )]));
        assert_eq!(tally.total_bps(), MIB);
        // A removed one neither.
        tally.apply(&EngineEvent::Removed {
            packages: vec![],
            links: vec![LinkId(2)],
        });
        assert_eq!(tally.total_bps(), 0);
        assert_eq!(tally.transfers(), 0);
        // A link that starts is counted at the speed it reports.
        tally.apply(&EngineEvent::LinksUpserted(vec![link(
            3,
            LinkState::Downloading,
            KIB,
        )]));
        assert_eq!(tally.total_bps(), KIB);
        // A new snapshot replaces everything.
        tally.reset_from(&[]);
        assert_eq!(tally.total_bps(), 0);
    }

    #[test]
    fn the_tooltip_names_the_app_and_the_speed_in_the_language() {
        assert_eq!(tooltip(0, Language::En), "Ferrofetch");
        assert_eq!(
            tooltip(MIB + MIB / 2, Language::En),
            "Ferrofetch – 1.5 MB/s"
        );
        assert_eq!(
            tooltip(MIB + MIB / 2, Language::De),
            "Ferrofetch – 1,5 MB/s"
        );
    }
}
