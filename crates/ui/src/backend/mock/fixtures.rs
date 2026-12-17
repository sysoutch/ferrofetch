//! The mock's starting lists: six packages and forty-three links that between them show
//! every `LinkState`, every `Availability`, both lists, one package being extracted, a
//! download about to finish and the parts of a video. `generated` builds a large list for performance checks.

use std::collections::{HashMap, HashSet};

use ferrofetch_shared::links::{find_urls, with_media_part, MediaPart};
use ferrofetch_shared::{
    Availability, ExtractState, LinkId, LinkInfo, LinkState, ListKind, PackageId, PackageInfo,
    Priority, RunState, Settings,
};

use super::model::Model;

const KIB: u64 = 1024;
const MIB: u64 = KIB * KIB;
const GIB: u64 = MIB * KIB;
/// A fixed point in time (2026-12-01) so the fixture never changes between runs.
const FIXTURE_TIME: i64 = 1_796_083_200;
/// Seconds between the "added" times of consecutive fixture links.
const ADDED_STEP: i64 = 37;
const MOCK_DOWNLOAD_DIR: &str = "C:\\Users\\Public\\Downloads";
/// Links per package in a generated list, unless the caller asks for a package count.
const GENERATED_PACKAGE_SIZE: usize = 100;
/// Every tenth generated package (the tenth, twentieth, …) goes to the Link Grabber, so
/// a list of a few big packages stays in Downloads.
const GENERATED_GRABBER_EVERY: usize = 10;
/// The video page of the fixture's video parts.
const SAMPLE_CLIP_PAGE: &str = "https://video.example/watch?v=clip";
/// Seed for the mock's jitter.
const RNG_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

#[allow(clippy::too_many_arguments)] // one field each, read side by side in the table
pub fn link(
    id: LinkId,
    package_id: PackageId,
    host: &str,
    name: &str,
    size: Option<u64>,
    state: LinkState,
    availability: Availability,
    added_at: i64,
) -> LinkInfo {
    LinkInfo {
        id,
        package_id,
        url: format!("https://{host}/{name}"),
        name: name.into(),
        host: host.into(),
        size,
        state,
        availability,
        enabled: true,
        priority: Priority::Default,
        resumable: Some(true),
        checksum: None,
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at,
        finished_at: None,
        comment: String::new(),
        pending_intake: None,
        scan_progress: None,
    }
}

pub fn package(
    id: PackageId,
    list: ListKind,
    name: &str,
    links: Vec<LinkId>,
    added_at: i64,
) -> PackageInfo {
    PackageInfo {
        id,
        list,
        name: name.into(),
        save_to: format!("{MOCK_DOWNLOAD_DIR}\\{name}"),
        comment: String::new(),
        priority: Priority::Default,
        archive_password: None,
        auto_extract: true,
        extract_state: ExtractState::Idle,
        links,
        added_at,
        finish_announced: false,
        extracted: Vec::new(),
    }
}

/// One row of the fixture table: name, size, state, availability, bytes already loaded.
type Row<N> = (N, Option<u64>, LinkState, Availability, u64);

fn mock_settings() -> Settings {
    let mut settings = Settings::default();
    settings.general.download_dir = MOCK_DOWNLOAD_DIR.into();
    settings.general.speed_limit_bps = Some(2 * MIB);
    // As after the engine's first start, which fills in the download folder.
    settings.revision = 1;
    settings
}

struct Builder {
    packages: Vec<PackageInfo>,
    links: HashMap<LinkId, LinkInfo>,
    next_id: u64,
}

impl Builder {
    fn new() -> Self {
        Self {
            packages: Vec::new(),
            links: HashMap::new(),
            next_id: 0,
        }
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    fn add<N: AsRef<str>>(
        &mut self,
        list: ListKind,
        name: &str,
        host: &str,
        rows: Vec<Row<N>>,
    ) -> PackageId {
        let package_id = PackageId(self.id());
        let mut ids = Vec::new();
        for (name, size, state, availability, loaded) in rows {
            let id = LinkId(self.id());
            let added = FIXTURE_TIME + self.next_id as i64 * ADDED_STEP;
            let mut info = link(
                id,
                package_id,
                host,
                name.as_ref(),
                size,
                state,
                availability,
                added,
            );
            info.bytes_loaded = loaded;
            if info.state == LinkState::Finished {
                info.finished_at = Some(added + ADDED_STEP);
            }
            self.links.insert(id, info);
            ids.push(id);
        }
        let added = FIXTURE_TIME + package_id.0 as i64 * ADDED_STEP;
        self.packages
            .push(package(package_id, list, name, ids, added));
        package_id
    }

    fn finish(self, warnings: Vec<String>) -> Model {
        Model {
            packages: self.packages,
            links: self.links,
            // Running, so the fixture's downloading links really move.
            run_state: RunState::Running,
            settings: mock_settings(),
            warnings,
            prompts: Vec::new(),
            next_id: self.next_id,
            rng: RNG_SEED,
            refused_saves: 0,
            last_opened: None,
            last_remove_mode: None,
            checks: Vec::new(),
            auto_start: Vec::new(),
            proxy_passwords: HashSet::new(),
            fail_next_secret: false,
            secret_store_available: true,
            fail_next_save: false,
            refuse_saves: 0,
            events_after_error: Vec::new(),
            tool_downloads: 0,
            fail_next_tool_get: false,
        }
    }
}

pub fn standard() -> Model {
    use Availability as A;
    use LinkState as S;
    let mut b = Builder::new();

    // Downloads: one big transfer under way, one about to finish, some queued and done.
    b.add(
        ListKind::Downloads,
        "Ubuntu 26.04 ISO",
        "releases.example.org",
        vec![
            (
                "ubuntu-26.04-desktop-amd64.iso",
                Some(6 * GIB),
                S::Downloading,
                A::Online,
                2 * GIB,
            ),
            (
                "ubuntu-26.04-live-server-amd64.iso",
                Some(3 * GIB),
                S::Queued,
                A::Online,
                0,
            ),
            ("SHA256SUMS", Some(2 * KIB), S::Finished, A::Online, 2 * KIB),
            ("SHA256SUMS.gpg", Some(KIB), S::Finished, A::Online, KIB),
            (
                "release-notes.pdf",
                Some(121 * MIB),
                S::Downloading,
                A::Online,
                120 * MIB,
            ),
            (
                "ubuntu-26.04-netboot-amd64.tar.gz",
                Some(88 * MIB),
                S::Queued,
                A::Online,
                0,
            ),
            (
                "ubuntu-26.04-wsl-amd64.wsl",
                Some(640 * MIB),
                S::Queued,
                A::Online,
                0,
            ),
        ],
    );

    // Downloads: every part finished, the archive is being unpacked.
    let photos = b.add(
        ListKind::Downloads,
        "Holiday photos 2026",
        "files.example.net",
        (1..=6)
            .map(|part| {
                let name = format!("holiday-photos-2026.part{part}.rar");
                (name, Some(500 * MIB), S::Finished, A::Online, 500 * MIB)
            })
            .collect(),
    );
    if let Some(p) = b.packages.iter_mut().find(|p| p.id == photos) {
        p.extract_state = ExtractState::Extracting { percent: 40 };
        p.finish_announced = true;
    }

    // Downloads: the states a download can end up in.
    let talks = b.add(
        ListKind::Downloads,
        "Conference talks",
        "media.example.com",
        vec![
            (
                "keynote.mp4",
                Some(1_800 * MIB),
                S::Waiting { seconds_left: 42 },
                A::Online,
                0,
            ),
            (
                "panel-discussion.mp4",
                Some(950 * MIB),
                S::NeedsInput { prompt_id: 0 },
                A::Online,
                0,
            ),
            (
                "workshop-part1.mp4",
                Some(1_200 * MIB),
                S::Failed {
                    reason: "The server closed the connection.".into(),
                },
                A::Online,
                300 * MIB,
            ),
            (
                "workshop-part2.mp4",
                Some(1_150 * MIB),
                S::Skipped {
                    reason: "A file with this name already exists.".into(),
                },
                A::Online,
                0,
            ),
            ("lightning-talks.mp4", None, S::Offline, A::Offline, 0),
            (
                "closing.mp4",
                Some(400 * MIB),
                S::Stopped,
                A::Online,
                150 * MIB,
            ),
            ("slides.zip", Some(35 * MIB), S::Queued, A::Online, 0),
            (
                "transcript.txt",
                Some(180 * KIB),
                S::Checking,
                A::Unknown,
                0,
            ),
            (
                "speaker-photos.zip",
                Some(260 * MIB),
                S::Queued,
                A::Online,
                0,
            ),
        ],
    );
    // One link switched off, to show that state too.
    if let Some(id) = b
        .packages
        .iter()
        .find(|p| p.id == talks)
        .and_then(|p| p.links.last())
    {
        if let Some(link) = b.links.get_mut(id) {
            link.enabled = false;
        }
    }

    // Downloads: the parts of a video (its page on a video host), one on its way.
    let clip = b.add(
        ListKind::Downloads,
        "Sample clip",
        "video.example",
        vec![
            (
                "Sample clip.mp4",
                Some(250 * MIB),
                S::Downloading,
                A::Online,
                100 * MIB,
            ),
            (
                "Sample clip.en.vtt",
                Some(38 * KIB),
                S::Finished,
                A::Online,
                38 * KIB,
            ),
            ("Sample clip.jpg", Some(96 * KIB), S::Queued, A::Online, 0),
        ],
    );
    let parts = [
        MediaPart::Video,
        MediaPart::Subtitles("en".into()),
        MediaPart::Thumbnail,
    ];
    let page = find_urls(SAMPLE_CLIP_PAGE).into_iter().next();
    let ids = b
        .packages
        .iter()
        .find(|p| p.id == clip)
        .map(|p| p.links.clone())
        .unwrap_or_default();
    for (id, part) in ids.iter().zip(&parts) {
        if let (Some(link), Some(page)) = (b.links.get_mut(id), page.as_ref()) {
            link.url = with_media_part(page, part).to_string();
        }
    }

    // Link Grabber: links still being checked, with every availability.
    b.add(
        ListKind::Grabber,
        "Pasted links",
        "mirror.example.org",
        vec![
            ("dataset-readme.md", Some(12 * KIB), S::Queued, A::Online, 0),
            ("archive-index.html", None, S::Queued, A::WebPage, 0),
            ("broken-link.bin", None, S::Offline, A::Offline, 0),
            ("stream.m3u8", None, S::Queued, A::Unsupported, 0),
            ("pending-1.zip", None, S::Checking, A::Unknown, 0),
            ("pending-2.zip", None, S::Checking, A::Unknown, 0),
            ("tools-win-x64.zip", Some(73 * MIB), S::Queued, A::Online, 0),
            (
                "tools-linux-x64.tar.xz",
                Some(69 * MIB),
                S::Queued,
                A::Online,
                0,
            ),
            ("tools-macos.dmg", Some(81 * MIB), S::Queued, A::Online, 0),
            ("checksums.txt", Some(KIB), S::Queued, A::Online, 0),
        ],
    );

    // Link Grabber: a second package, ready to be moved to Downloads.
    b.add(
        ListKind::Grabber,
        "Climate datasets",
        "data.example.edu",
        (1..=8)
            .map(|year| {
                let name = format!("temperature-{}.csv.gz", 2018 + year);
                (name, Some((40 + year * 3) * MIB), S::Queued, A::Online, 0)
            })
            .collect(),
    );

    b.finish(vec![
        "One entry of the download list could not be read and was left out (mock).".into(),
    ])
}

/// `count` links in packages of `GENERATED_PACKAGE_SIZE` (or spread over `packages`
/// packages), cycling through the states.
pub fn generated(count: usize, packages: Option<usize>) -> Model {
    use Availability as A;
    use LinkState as S;
    let states = [
        (S::Queued, A::Online),
        (S::Finished, A::Online),
        (S::Queued, A::Online),
        (
            S::Failed {
                reason: "The server answered 503.".into(),
            },
            A::Online,
        ),
        (S::Stopped, A::Online),
        (S::Offline, A::Offline),
        (S::Queued, A::Online),
        (
            S::Skipped {
                reason: "Already on disk.".into(),
            },
            A::Online,
        ),
    ];
    let mut b = Builder::new();
    let package_size = match packages {
        Some(n) if n > 0 => count.div_ceil(n).max(1),
        _ => GENERATED_PACKAGE_SIZE,
    };
    let packages = count.div_ceil(package_size);
    let mut made = 0;
    for p in 0..packages {
        let in_this = package_size.min(count - made);
        let rows: Vec<Row<String>> = (0..in_this)
            .map(|i| {
                let (state, availability) = states[(made + i) % states.len()].clone();
                let size = (1 + ((made + i) % 400) as u64) * MIB;
                let loaded = if state == S::Finished { size } else { 0 };
                let name = format!("file-{:05}.bin", made + i + 1);
                (name, Some(size), state, availability, loaded)
            })
            .collect();
        made += in_this;
        let list = if p % GENERATED_GRABBER_EVERY == GENERATED_GRABBER_EVERY - 1 {
            ListKind::Grabber
        } else {
            ListKind::Downloads
        };
        b.add(
            list,
            &format!("Batch {:03}", p + 1),
            "bulk.example.org",
            rows,
        );
    }
    let mut model = b.finish(Vec::new());
    if count == 0 {
        // Nothing to run: an empty list starts stopped, as the engine would.
        model.run_state = RunState::Stopped;
    }
    model
}
