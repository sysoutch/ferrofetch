//! What each column shows for a package and for a link. Sizes, speeds, times and
//! percentages go through `ferrofetch_shared::view::format` in the UI language.

use std::cell::Cell;
use std::rc::Rc;

use ferrofetch_shared::view::format;
use ferrofetch_shared::view::rows::{PackageStatus, RowRef};
use ferrofetch_shared::view::sort::Column;
use ferrofetch_shared::{Availability, Language, LinkInfo, LinkState, Priority, ScanProgress};
use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsValue;

use super::row::RowData;
use super::TableState;
use crate::backend;
use crate::components::icon::{Icon, IconName};
use crate::i18n::{self, t, Key};
use crate::state::{perform, stores};

const MS_PER_SEC: f64 = 1000.0;

pub fn column_label(column: Column) -> Key {
    match column {
        Column::Name => Key::ColName,
        Column::Size => Key::ColSize,
        Column::Host => Key::ColHost,
        Column::Status => Key::ColStatus,
        Column::Availability => Key::ColAvailability,
        Column::Speed => Key::ColSpeed,
        Column::Eta => Key::ColEta,
        Column::Loaded => Key::ColLoaded,
        Column::Connections => Key::ColConnections,
        Column::Priority => Key::ColPriority,
        Column::SaveTo => Key::ColSaveTo,
        Column::Added => Key::ColAdded,
        Column::Finished => Key::ColFinished,
        Column::Comment => Key::ColComment,
    }
}

pub fn priority_label(priority: Priority) -> Key {
    match priority {
        Priority::Highest => Key::PriorityHighest,
        Priority::Higher => Key::PriorityHigher,
        Priority::Default => Key::PriorityDefault,
        Priority::Lower => Key::PriorityLower,
        Priority::Lowest => Key::PriorityLowest,
    }
}

/// How a status reads at a glance; CSS gives each tone its colour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Active,
    Waiting,
    Done,
    Problem,
    Quiet,
}

impl Tone {
    pub fn attr(self) -> &'static str {
        match self {
            Tone::Active => "active",
            Tone::Waiting => "waiting",
            Tone::Done => "done",
            Tone::Problem => "problem",
            Tone::Quiet => "quiet",
        }
    }
}

/// A status cell's content: words, tone, and a progress bar for a transfer.
#[derive(Clone, PartialEq)]
struct Status {
    text: String,
    tone: Tone,
    /// `Some` shows the bar; the inner value is the percentage when the size is known.
    progress: Option<Option<u8>>,
}

/// `label: detail`, as the engine's reasons are shown.
fn with_detail(label: Key, detail: &str) -> String {
    if detail.is_empty() {
        t(label).to_string()
    } else {
        format!("{}: {detail}", t(label))
    }
}

fn link_status(link: &LinkInfo, language: Language) -> Status {
    let plain = |key: Key, tone: Tone| Status {
        text: t(key).to_string(),
        tone,
        progress: None,
    };
    // Switched off counts more than whatever state it is in.
    if !link.enabled {
        return plain(Key::LinkDisabled, Tone::Quiet);
    }
    match &link.state {
        LinkState::Queued => plain(Key::LinkQueued, Tone::Quiet),
        LinkState::Checking => match link.scan_progress {
            Some(progress) => Status {
                text: scan_progress_text(progress),
                tone: Tone::Waiting,
                progress: None,
            },
            None => plain(Key::LinkChecking, Tone::Waiting),
        },
        LinkState::Downloading => {
            let pct = format::percent(link.bytes_loaded, link.size);
            Status {
                text: pct
                    .map(|p| format::percent_text(p, language))
                    .unwrap_or_else(|| t(Key::LinkDownloading).to_string()),
                tone: Tone::Active,
                progress: Some(pct),
            }
        }
        LinkState::Waiting { seconds_left } => Status {
            text: format!(
                "{} {}",
                t(Key::LinkWaiting),
                format::eta(Some(u64::from(*seconds_left)), language)
            ),
            tone: Tone::Waiting,
            progress: None,
        },
        LinkState::NeedsInput { .. } => plain(Key::LinkNeedsInput, Tone::Waiting),
        LinkState::Finished => plain(Key::LinkFinished, Tone::Done),
        LinkState::Failed { reason } => Status {
            text: with_detail(Key::LinkFailed, reason),
            tone: Tone::Problem,
            progress: None,
        },
        LinkState::Skipped { reason } => Status {
            text: with_detail(Key::LinkSkipped, reason),
            tone: Tone::Quiet,
            progress: None,
        },
        LinkState::Offline => plain(Key::LinkOffline, Tone::Problem),
        LinkState::Stopped => plain(Key::LinkStopped, Tone::Quiet),
    }
}

/// A deep scan under way: "Scanning: 3 pages read · 5 waiting · 12 files".
fn scan_progress_text(p: ScanProgress) -> String {
    format!(
        "{}: {} {} · {} {} · {} {}",
        t(Key::LinkScanning),
        p.pages_read,
        t(Key::ScanPagesRead),
        p.pages_waiting,
        t(Key::ScanPagesWaiting),
        p.files_found,
        t(Key::ScanFilesFound),
    )
}

fn package_status(status: &PackageStatus, percent: Option<u8>, language: Language) -> Status {
    let plain = |key: Key, tone: Tone| Status {
        text: t(key).to_string(),
        tone,
        progress: None,
    };
    match status {
        PackageStatus::Extracting { percent } => Status {
            text: format!(
                "{} {}",
                t(Key::PackageExtracting),
                format::percent_text(*percent, language)
            ),
            tone: Tone::Active,
            progress: Some(Some(*percent)),
        },
        PackageStatus::ExtractFailed { reason } => Status {
            text: with_detail(Key::PackageExtractFailed, reason),
            tone: Tone::Problem,
            progress: None,
        },
        PackageStatus::NeedsPassword => plain(Key::PackageNeedsPassword, Tone::Waiting),
        PackageStatus::Downloading => Status {
            text: percent
                .map(|p| format::percent_text(p, language))
                .unwrap_or_else(|| t(Key::LinkDownloading).to_string()),
            tone: Tone::Active,
            progress: Some(percent),
        },
        PackageStatus::Waiting { seconds_left } => Status {
            text: format!(
                "{} {}",
                t(Key::LinkWaiting),
                format::eta(Some(u64::from(*seconds_left)), language)
            ),
            tone: Tone::Waiting,
            progress: None,
        },
        PackageStatus::NeedsInput => plain(Key::LinkNeedsInput, Tone::Waiting),
        PackageStatus::Checking => plain(Key::LinkChecking, Tone::Waiting),
        PackageStatus::Queued => plain(Key::LinkQueued, Tone::Quiet),
        PackageStatus::Finished => plain(Key::LinkFinished, Tone::Done),
        PackageStatus::Extracted => plain(Key::PackageExtracted, Tone::Done),
        PackageStatus::Failed => plain(Key::LinkFailed, Tone::Problem),
        PackageStatus::Stopped => plain(Key::LinkStopped, Tone::Quiet),
        PackageStatus::Skipped => plain(Key::LinkSkipped, Tone::Quiet),
        PackageStatus::Offline => plain(Key::LinkOffline, Tone::Problem),
        PackageStatus::Disabled => plain(Key::LinkDisabled, Tone::Quiet),
    }
}

/// A Unix time as the UI language writes a short date and time.
fn date_time(secs: Option<i64>, language: Language) -> String {
    let Some(secs) = secs else {
        return String::new();
    };
    let date = js_sys::Date::new(&JsValue::from_f64(secs as f64 * MS_PER_SEC));
    let options = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&options, &"dateStyle".into(), &"short".into());
    let _ = js_sys::Reflect::set(&options, &"timeStyle".into(), &"short".into());
    date.to_locale_string(i18n::lang_tag(language), &options)
        .into()
}

/// The text of a plain (not name, not status) cell.
fn plain_text(data: RowData, column: Column, language: Language) -> String {
    let size = |n: Option<u64>| n.map(|n| format::bytes(n, language)).unwrap_or_default();
    let count = |n: u64| if n == 0 { String::new() } else { n.to_string() };
    match data {
        RowData::Link { info } => info
            .try_with(|l| match column {
                Column::Size => size(l.size),
                Column::Loaded => {
                    size((l.bytes_loaded > 0 || l.size.is_some()).then_some(l.bytes_loaded))
                }
                Column::Host => l.host.clone(),
                Column::Speed => format::speed(l.speed_bps, language),
                // A time left only means something while the bytes come in.
                Column::Eta => match l.state {
                    LinkState::Downloading => format::eta(l.eta_secs, language),
                    _ => String::new(),
                },
                Column::Connections => count(u64::from(l.connections)),
                Column::Priority => t(priority_label(l.priority)).to_string(),
                Column::Added => date_time(Some(l.added_at), language),
                Column::Finished => date_time(l.finished_at, language),
                Column::Comment => l.comment.clone(),
                Column::SaveTo | Column::Name | Column::Status | Column::Availability => {
                    String::new()
                }
            })
            .unwrap_or_default(),
        RowData::Package { info, rollup } => {
            let r = rollup.get();
            info.try_with(|p| match column {
                Column::Size => size(r.size),
                Column::Loaded => size(Some(r.loaded)),
                Column::Host => r.hosts.join(", "),
                Column::Speed => format::speed(r.speed, language),
                Column::Eta => {
                    if r.speed > 0 {
                        format::eta(r.eta, language)
                    } else {
                        String::new()
                    }
                }
                Column::Connections => count(u64::from(r.connections)),
                Column::Priority => t(priority_label(p.priority)).to_string(),
                Column::SaveTo => p.save_to.clone(),
                Column::Added => date_time(Some(p.added_at), language),
                Column::Finished => String::new(),
                Column::Comment => p.comment.clone(),
                Column::Name | Column::Status | Column::Availability => String::new(),
            })
            .unwrap_or_default()
        }
    }
}

/// Columns whose values line up on the right, as numbers do.
fn is_numeric(column: Column) -> bool {
    matches!(
        column,
        Column::Size | Column::Loaded | Column::Speed | Column::Eta | Column::Connections
    )
}

#[component]
pub fn Cell(row: RowRef, data: RowData, column: Column, table: TableState) -> impl IntoView {
    let class = format!(
        "tt-cell tt-c-{}{}",
        column.name(),
        if is_numeric(column) { " tt-num" } else { "" }
    );
    let content = match column {
        Column::Name => view! { <NameCell row=row data=data table=table/> }.into_any(),
        Column::Status => view! { <StatusCell data=data/> }.into_any(),
        Column::Availability => view! { <AvailabilityCell data=data/> }.into_any(),
        _ => {
            let text = Memo::new(move |_| plain_text(data, column, i18n::language()));
            view! { <span class="tt-text" title=move || text.get()>{move || text.get()}</span> }
                .into_any()
        }
    };
    view! {
        <div class=class role="gridcell">
            {content}
        </div>
    }
}

#[component]
fn StatusCell(data: RowData) -> impl IntoView {
    let status = Memo::new(move |_| {
        let language = i18n::language();
        match data {
            RowData::Link { info } => info.try_with(|l| link_status(l, language)),
            RowData::Package { rollup, .. } => {
                Some(rollup.with(|r| package_status(&r.status, r.percent, language)))
            }
        }
        .unwrap_or(Status {
            text: String::new(),
            tone: Tone::Quiet,
            progress: None,
        })
    });
    let bar = move || {
        status.with(|s| s.progress).map(|pct| {
            // An unknown size shows a bar without a fill amount: moving, not measured.
            let style = pct.map(|p| format!("--progress:{p}%")).unwrap_or_default();
            view! {
                <span class="tt-progress" class:is-unknown=pct.is_none() aria-hidden="true">
                    <span class="tt-progress-fill" style=style></span>
                </span>
            }
        })
    };
    view! {
        <span class="tt-status" data-tone=move || status.with(|s| s.tone.attr())>
            {bar}
            <span class="tt-text" title=move || status.with(|s| s.text.clone())>
                {move || status.with(|s| s.text.clone())}
            </span>
        </span>
    }
}

/// What the availability column says for a link: the check's result, or that it is
/// being checked. The words carry the state; icon and colour only repeat it.
fn availability_of(link: &LinkInfo) -> (Key, IconName, Tone) {
    if link.state == LinkState::Checking {
        return (Key::LinkChecking, IconName::Hourglass, Tone::Waiting);
    }
    availability_look(link.availability)
}

pub fn availability_look(a: Availability) -> (Key, IconName, Tone) {
    match a {
        Availability::Online => (Key::AvailOnline, IconName::Success, Tone::Done),
        Availability::Offline => (Key::AvailOffline, IconName::Error, Tone::Problem),
        Availability::WebPage => (Key::AvailWebPage, IconName::Globe, Tone::Waiting),
        Availability::Unsupported => (Key::AvailUnsupported, IconName::Blocked, Tone::Quiet),
        Availability::Unknown => (Key::AvailUnknown, IconName::Question, Tone::Quiet),
    }
}

/// A link's availability, or for a package what its links have: the same for all, or
/// how many are online. It reads the package's links like the roll-up does; only rows
/// in view exist, and the memo changes the page only when the words change.
#[component]
fn AvailabilityCell(data: RowData) -> impl IntoView {
    let look = Memo::new(move |_| match data {
        RowData::Link { info } => info.try_with(|l| {
            let (key, icon, tone) = availability_of(l);
            // A deep scan under way says how far it is, in the column the Grabber shows.
            let text = match l.scan_progress.filter(|_| l.state == LinkState::Checking) {
                Some(progress) => scan_progress_text(progress),
                None => t(key).to_string(),
            };
            (text, icon, tone)
        }),
        RowData::Package { info, .. } => {
            let links = stores().lists.links;
            let mut seen: Vec<(Key, IconName, Tone)> = Vec::new();
            let mut online = 0usize;
            let mut total = 0usize;
            links.with(|map| {
                info.try_with(|p| {
                    for id in &p.links {
                        if let Some(signal) = map.get(id) {
                            signal.try_with(|l| {
                                total += 1;
                                if l.availability == Availability::Online
                                    && l.state != LinkState::Checking
                                {
                                    online += 1;
                                }
                                let look = availability_of(l);
                                if !seen.contains(&look) {
                                    seen.push(look);
                                }
                            });
                        }
                    }
                })
            });
            let checking = seen.iter().any(|(k, ..)| *k == Key::LinkChecking);
            match seen.as_slice() {
                [] => None,
                [(key, icon, tone)] => Some((t(*key).to_string(), *icon, *tone)),
                _ if checking => Some((
                    t(Key::LinkChecking).to_string(),
                    IconName::Hourglass,
                    Tone::Waiting,
                )),
                _ => Some((
                    format!("{} {online}/{total}", t(Key::AvailOnline)),
                    IconName::Success,
                    if online == 0 {
                        Tone::Problem
                    } else {
                        Tone::Done
                    },
                )),
            }
        }
    });
    move || {
        look.get().map(|(text, icon, tone)| {
            let title = text.clone();
            view! {
                <span class="tt-avail" data-tone=tone.attr()>
                    <Icon name=icon/>
                    <span class="tt-text" title=title>{text}</span>
                </span>
            }
        })
    }
}

#[component]
fn NameCell(row: RowRef, data: RowData, table: TableState) -> impl IntoView {
    let name = Memo::new(move |_| match data {
        RowData::Link { info } => info.try_with(|l| l.name.clone()).unwrap_or_default(),
        RowData::Package { info, .. } => info.try_with(|p| p.name.clone()).unwrap_or_default(),
    });
    let package = match row {
        RowRef::Package(id) => Some(id),
        RowRef::Link(_) => None,
    };
    let renaming = move || table.renaming.get() == Some(row);
    let expander = package.map(|id| {
        let open = move || table.is_expanded(id);
        view! {
            <span
                class="tt-expander"
                class:is-open=open
                aria-hidden="true"
                title=move || if open() { t(Key::Collapse) } else { t(Key::Expand) }
                // Opening a package is not a click on its row, nor the start of a drag.
                on:pointerdown=|event: web_sys::PointerEvent| event.stop_propagation()
                on:dblclick=|event: web_sys::MouseEvent| event.stop_propagation()
                on:click=move |event: web_sys::MouseEvent| {
                    event.stop_propagation();
                    table.set_expanded(id, None);
                }
            >
                <Icon name=IconName::Chevron/>
            </span>
        }
    });
    view! {
        {expander}
        <Show
            when=renaming
            fallback=move || view! { <span class="tt-text tt-name" title=move || name.get()>{move || name.get()}</span> }
        >
            <RenameField row=row data=data table=table current=name.get_untracked()/>
        </Show>
    }
}

/// F2: the name becomes a field. Enter or leaving the field commits, Escape cancels;
/// an empty or unchanged name changes nothing. The list keeps showing the engine's
/// name: a rename it refuses arrives as a warning and the old name simply stays.
#[component]
fn RenameField(row: RowRef, data: RowData, table: TableState, current: String) -> impl IntoView {
    let input = NodeRef::<html::Input>::new();
    Effect::new(move |_| {
        if let Some(element) = input.get() {
            let _ = element.focus();
            // After the value has been set, so the whole name is selected.
            request_animation_frame(move || element.select());
        }
    });
    // Plain shared state, not reactive values: the field is taken down when it
    // finishes, and the browser blurs it while doing so, after this view's reactive
    // values are gone. Enter, then that blur: it finishes once only.
    let finished = Rc::new(Cell::new(false));
    let original = current.clone();
    let finish: Rc<dyn Fn(bool, String)> = Rc::new(move |commit: bool, typed: String| {
        if finished.replace(true) {
            return;
        }
        table.renaming.set(None);
        table.focus_cursor();
        let name = typed.trim().to_string();
        if !commit || name.is_empty() || name == original {
            return;
        }
        match data {
            RowData::Package { info, .. } => {
                if let Some(id) = info.try_with_untracked(|p| p.id) {
                    perform(backend::update_package(ferrofetch_shared::PackagePatch {
                        id,
                        name: Some(name),
                        save_to: None,
                        comment: None,
                        archive_password: None,
                        auto_extract: None,
                    }));
                }
            }
            RowData::Link { info } => {
                if let Some(id) = info.try_with_untracked(|l| l.id) {
                    perform(backend::update_link(ferrofetch_shared::LinkPatch {
                        id,
                        name: Some(name),
                        comment: None,
                    }));
                }
            }
        }
    });
    let on_blur = {
        let finish = Rc::clone(&finish);
        move |event: web_sys::FocusEvent| finish(true, event_target_value(&event))
    };
    let _ = row;
    view! {
        <input
            node_ref=input
            class="tt-rename"
            type="text"
            spellcheck="false"
            aria-label=move || t(Key::RenameLabel)
            prop:value=current
            on:keydown=move |event: web_sys::KeyboardEvent| {
                match event.key().as_str() {
                    "Enter" => {
                        event.prevent_default();
                        finish(true, event_target_value(&event));
                    }
                    "Escape" => {
                        event.prevent_default();
                        finish(false, String::new());
                    }
                    _ => {}
                }
                // Typing in the field is not a command for the list.
                event.stop_propagation();
            }
            on:blur=on_blur
            on:click=|event: web_sys::MouseEvent| event.stop_propagation()
            on:dblclick=|event: web_sys::MouseEvent| event.stop_propagation()
            on:pointerdown=|event: web_sys::PointerEvent| event.stop_propagation()
        />
    }
}
