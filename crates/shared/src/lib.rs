//! Types shared by the engine, the desktop shell and the front end.

mod events;
mod ids;
mod link;
pub mod links;
mod package;
pub mod packaging;
mod paths;
mod requests;
mod rules;
mod settings;
pub mod view;

pub use events::*;
pub use ids::*;
pub use link::*;
pub use package::*;
pub use paths::*;
pub use requests::*;
pub use rules::*;
pub use settings::*;

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_link() -> LinkInfo {
        LinkInfo {
            id: LinkId(7),
            package_id: PackageId(3),
            url: "https://example.com/a.bin".into(),
            name: "a.bin".into(),
            host: "example.com".into(),
            size: Some(1024),
            state: LinkState::Waiting { seconds_left: 12 },
            availability: Availability::Online,
            enabled: true,
            priority: Priority::Higher,
            resumable: Some(true),
            checksum: Some(Checksum {
                kind: ChecksumKind::Sha256,
                hex: "ab".repeat(32),
            }),
            bytes_loaded: 512,
            speed_bps: 2048,
            eta_secs: Some(9),
            connections: 4,
            added_at: 1_700_000_000,
            finished_at: None,
            comment: "note".into(),
            pending_intake: Some(IntakeChoices {
                paste: 7,
                save_to: Some("D:/x".into()),
                package_name: None,
                priority: Priority::Higher,
                auto_extract: Some(false),
                archive_password: Some("pw".into()),
                auto_start: true,
            }),
            scan_progress: Some(ScanProgress {
                pages_read: 2,
                pages_waiting: 5,
                files_found: 9,
            }),
        }
    }

    fn sample_package() -> PackageInfo {
        PackageInfo {
            id: PackageId(3),
            list: ListKind::Downloads,
            name: "pack".into(),
            save_to: "C:/dl".into(),
            comment: String::new(),
            priority: Priority::Default,
            archive_password: Some("pw".into()),
            auto_extract: true,
            extract_state: ExtractState::Extracting { percent: 40 },
            links: vec![LinkId(7)],
            added_at: 1_700_000_000,
            finish_announced: false,
            extracted: Vec::new(),
        }
    }

    #[test]
    fn settings_default_values() {
        let s = Settings::default();
        assert_eq!(
            (
                s.general.max_downloads,
                s.general.max_chunks,
                s.general.max_per_host,
                s.general.max_retries
            ),
            (3, 4, 2, 5)
        );
        assert_eq!(s.general.file_exists, FileExistsPolicy::Ask);
        assert!(!s.grabber.clipboard_watch);
        assert!(s.extraction.enabled);
        assert_eq!(
            (s.grabber.check_parallel, s.grabber.check_per_host),
            (4, 1)
        );
        assert_eq!(s.general.speed_limit_bps, None);
        assert!(!s.general.speed_limit_enabled);
        assert_eq!(s.connection.connect_timeout_secs, 30);
        assert_eq!(s.connection.read_timeout_secs, 60);
        assert!(s.connection.user_agent.starts_with("Ferrofetch/"));
        assert!(s.tray.notify_finished && s.tray.notify_failed && !s.tray.close_to_tray);
        assert_eq!(s.appearance.theme, Theme::System);
        assert_eq!(s.appearance.language, Language::En);
        assert_eq!(s.appearance.density, Density::Comfortable);
        assert_eq!(s.extraction.target, ExtractTarget::SameFolder);
    }

    #[test]
    fn settings_json_tolerates_missing_fields() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s, Settings::default());
    }

    #[test]
    fn nested_partial_settings_keep_other_defaults() {
        let s: Settings = serde_json::from_str(r#"{"general":{"max_downloads":9}}"#).unwrap();
        assert_eq!(s.general.max_downloads, 9);
        assert_eq!(s.general.max_chunks, 4);
    }

    #[test]
    fn event_round_trips() {
        let settings = Settings::default();
        let events = vec![
            EngineEvent::PackagesUpserted(vec![sample_package()]),
            EngineEvent::LinksUpserted(vec![sample_link()]),
            EngineEvent::Removed {
                packages: vec![PackageId(1)],
                links: vec![LinkId(2), LinkId(3)],
            },
            EngineEvent::Reordered {
                list: ListKind::Grabber,
                packages: vec![PackageId(2), PackageId(1)],
            },
            EngineEvent::Progress(vec![ProgressTick {
                id: LinkId(7),
                bytes_loaded: 10,
                speed_bps: 20,
                eta_secs: None,
                connections: 2,
            }]),
            EngineEvent::RunStateChanged(RunState::StoppingAfterCurrent),
            EngineEvent::SettingsChanged(settings.into()),
            EngineEvent::Prompt(UserPrompt {
                id: 5,
                kind: PromptKind::FileExists {
                    path: "C:/x".into(),
                },
            }),
            EngineEvent::Prompt(UserPrompt {
                id: 6,
                kind: PromptKind::ArchivePassword {
                    archive: "a.rar".into(),
                },
            }),
            EngineEvent::Prompt(UserPrompt {
                id: 8,
                kind: PromptKind::Plugin { text: "hi".into() },
            }),
            EngineEvent::PromptClosed(5),
            EngineEvent::Notice(Notice::PackageFinished { name: "p".into() }),
            EngineEvent::Notice(Notice::PackageFailed {
                name: "p".into(),
                reason: "r".into(),
            }),
            EngineEvent::Notice(Notice::AllFinished),
            EngineEvent::Notice(Notice::Warning { text: "w".into() }),
            EngineEvent::Notice(Notice::ScanFinished {
                text: "s".into(),
                complete: false,
            }),
            EngineEvent::SecretStoreChanged { available: false },
        ];
        for event in events {
            let json = serde_json::to_string(&event).unwrap();
            let back: EngineEvent = serde_json::from_str(&json).unwrap();
            assert_eq!(back, event, "round trip through {json}");
        }
    }

    /// A link as sent before deep scans existed (no `scan_progress`) still loads.
    #[test]
    fn a_link_without_scan_progress_loads() {
        let mut json = serde_json::to_value(sample_link()).unwrap();
        json.as_object_mut().unwrap().remove("scan_progress");
        let link: LinkInfo = serde_json::from_value(json).unwrap();
        assert_eq!(link.scan_progress, None);
        assert_eq!(
            LinkInfo {
                scan_progress: None,
                ..sample_link()
            },
            link
        );
    }

    /// The page and the shell read `settings_changed` as the settings object itself under
    /// `value`; how the variant holds it in memory must not show on the wire.
    #[test]
    fn settings_changed_carries_the_plain_settings_object() {
        let mut settings = Settings::default();
        settings.general.max_downloads = 7;
        let json = serde_json::to_value(EngineEvent::SettingsChanged(settings.clone().into()))
            .unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "type": "settings_changed",
                "value": serde_json::to_value(&settings).unwrap(),
            })
        );
        let back: EngineEvent = serde_json::from_value(json).unwrap();
        assert!(matches!(back, EngineEvent::SettingsChanged(s) if *s == settings));
    }

    #[test]
    fn every_link_state_round_trips() {
        let states = [
            LinkState::Queued,
            LinkState::Checking,
            LinkState::Downloading,
            LinkState::Waiting { seconds_left: 3 },
            LinkState::NeedsInput { prompt_id: 4 },
            LinkState::Finished,
            LinkState::Failed { reason: "x".into() },
            LinkState::Skipped { reason: "y".into() },
            LinkState::Offline,
            LinkState::Stopped,
        ];
        for state in states {
            let back: LinkState =
                serde_json::from_str(&serde_json::to_string(&state).unwrap()).unwrap();
            assert_eq!(back, state);
        }
    }

    #[test]
    fn enums_use_adjacent_tagging() {
        let json = serde_json::to_value(LinkState::Waiting { seconds_left: 5 }).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"type": "waiting", "value": {"seconds_left": 5}})
        );
        let json = serde_json::to_value(RunState::StoppingAfterCurrent).unwrap();
        assert_eq!(json, serde_json::json!({"type": "stopping_after_current"}));
    }

    #[test]
    fn ids_serialise_as_plain_numbers() {
        assert_eq!(serde_json::to_string(&LinkId(42)).unwrap(), "42");
        assert_eq!(serde_json::from_str::<PackageId>("9").unwrap(), PackageId(9));
    }

    #[test]
    fn priority_orders_highest_last() {
        assert!(Priority::Highest > Priority::Default && Priority::Default > Priority::Lowest);
        assert!(Priority::Lower < Priority::Default && Priority::Default < Priority::Higher);
        assert_eq!(Priority::default(), Priority::Default);
    }

    #[test]
    fn snapshot_and_requests_round_trip() {
        let snapshot = Snapshot {
            packages: vec![sample_package()],
            links: vec![sample_link()],
            run_state: RunState::Running,
            settings: Settings::default(),
            warnings: vec!["one row could not be read".into()],
            prompts: vec![UserPrompt {
                id: 3,
                kind: PromptKind::Plugin { text: "?".into() },
            }],
            secret_store_available: false,
        };
        let back: Snapshot = serde_json::from_str(&serde_json::to_string(&snapshot).unwrap()).unwrap();
        assert_eq!(back, snapshot);
        // Snapshots from before `warnings` existed still read.
        let mut old = serde_json::to_value(&snapshot).unwrap();
        old.as_object_mut().unwrap().remove("warnings");
        old.as_object_mut().unwrap().remove("prompts");
        old.as_object_mut().unwrap().remove("secret_store_available");
        let back: Snapshot = serde_json::from_value(old).unwrap();
        assert!(back.warnings.is_empty());
        assert!(back.prompts.is_empty());
        assert!(back.secret_store_available);

        let moves = [
            MoveTarget::Top,
            MoveTarget::Before(PackageId(2)),
            MoveTarget::IntoPackage {
                package: PackageId(1),
                index: 3,
            },
        ];
        for target in moves {
            let back: MoveTarget =
                serde_json::from_str(&serde_json::to_string(&target).unwrap()).unwrap();
            assert_eq!(back, target);
        }

        // Some(None) must survive: it means "clear the password".
        let patch = PackagePatch {
            id: PackageId(1),
            name: None,
            save_to: None,
            comment: None,
            archive_password: Some(None),
            auto_extract: None,
        };
        let json = serde_json::to_string(&patch).unwrap();
        let back: PackagePatch = serde_json::from_str(&json).unwrap();
        assert_eq!(back, patch);
    }

    #[test]
    fn rules_round_trip() {
        let rule = PackagizerRule {
            name: "pdfs".into(),
            enabled: true,
            when: RuleConditions {
                file_name: Some(TextMatch::Wildcard("*.pdf".into())),
                host: Some(TextMatch::Contains("example".into())),
                source_url: Some(TextMatch::Regex("^https".into())),
                extensions: vec!["pdf".into()],
                min_size: Some(1),
                max_size: Some(99),
            },
            then: RuleActions {
                save_to: Some("C:/docs".into()),
                priority: Some(Priority::Higher),
                ..RuleActions::default()
            },
        };
        let back: PackagizerRule =
            serde_json::from_str(&serde_json::to_string(&rule).unwrap()).unwrap();
        assert_eq!(back, rule);
    }
}
