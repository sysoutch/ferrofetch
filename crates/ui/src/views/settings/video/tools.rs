//! The two programs the video downloads use: yt-dlp (find it, choose it, download it
//! from its official release, check the app's own downloaded copy for an update, and
//! its version) and
//! ffmpeg (find it, choose it, and, while no path is set, which one the engine finds on
//! this computer). Only one of these calls runs at a time: while one does,
//! its button says so and every program button waits. The page never starts a program:
//! it stores paths, and the engine asks the stored path for its version.

use std::sync::Arc;

use ferrofetch_shared::view::video_page::{ffmpeg_looked_for, is_installed_copy};
use ferrofetch_shared::{path_style, PathStyle, ToolInstall, ToolProgram};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

use crate::backend;
use crate::components::dialogs::confirm::{ConfirmDialog, ConfirmRequest};
use crate::components::form::field::TypedField;
use crate::components::form::{editable, key_text, save_key, text_commit};
use crate::i18n::{t, Key};
use crate::state::{notices, stores};

const TOOL_PATH_KEY: &str = "video.tool_path";
const FFMPEG_PATH_KEY: &str = "video.ffmpeg_path";

/// The program call under way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Find(ToolProgram),
    Choose(ToolProgram),
    Get,
    Update,
}

/// What the last call of a group found, shown under its buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    NotFound,
    UpToDate,
    Installed,
}

impl Outcome {
    fn key(self) -> Key {
        match self {
            Outcome::NotFound => Key::VideoNotFound,
            Outcome::UpToDate => Key::VideoUpToDate,
            Outcome::Installed => Key::VideoToolInstalled,
        }
    }

    fn class(self) -> &'static str {
        match self {
            Outcome::NotFound => "field-hint",
            Outcome::UpToDate | Outcome::Installed => "row-status",
        }
    }
}

/// What the version line shows.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Version {
    /// Not answered yet.
    Unknown,
    /// The engine could not read it (the reason shows on hover).
    Failed(String),
    /// The engine asks no program: the switch is off or no path is set.
    Off,
    Known(String),
}

/// The state both groups share: the call under way and where each group's outcome goes.
#[derive(Clone, Copy)]
struct Calls {
    busy: RwSignal<Option<Call>>,
    tool_outcome: RwSignal<Option<Outcome>>,
    ffmpeg_outcome: RwSignal<Option<Outcome>>,
    /// Counts installs, so the version is asked again after one (same path, new file).
    installs: RwSignal<u32>,
    /// Where the app's own downloaded copy is, if there is one.
    installed: RwSignal<Option<String>>,
}

impl Calls {
    fn outcome(&self, program: ToolProgram) -> RwSignal<Option<Outcome>> {
        match program {
            ToolProgram::YtDlp => self.tool_outcome,
            ToolProgram::Ffmpeg => self.ffmpeg_outcome,
        }
    }

    /// Marks `call` as running; `false` when another one runs already.
    fn begin(&self, call: Call, program: ToolProgram) -> bool {
        if self.busy.get_untracked().is_some() {
            return false;
        }
        self.busy.set(Some(call));
        self.outcome(program).set(None);
        true
    }

    fn end(&self) {
        // The page may have been left meanwhile.
        self.busy.try_set(None);
    }

    /// Whether `path` is the app's own downloaded copy (the same file on Windows
    /// whatever the letter case; Windows style until the shell has said).
    fn is_copy(&self, path: &str) -> bool {
        let style = path_style().unwrap_or(PathStyle::Windows);
        self.installed
            .with_untracked(|copy| is_installed_copy(path, copy.as_deref(), style))
    }

    /// Asks where the app's own copy is. Not asked for by the user, so a failure only
    /// means no copy is known (and "Check for update" is not offered).
    fn ask_installed(&self) {
        let installed = self.installed;
        spawn_local(async move {
            let copy = backend::video_tool_installed().await.ok().flatten();
            installed.try_set(copy);
        });
    }
}

fn path_key(program: ToolProgram) -> &'static str {
    match program {
        ToolProgram::YtDlp => TOOL_PATH_KEY,
        ToolProgram::Ffmpeg => FFMPEG_PATH_KEY,
    }
}

/// Stores `path` as `program`'s path; a path the settings refuse says why in a toast.
fn store_path(program: ToolProgram, path: String) {
    if let Err(problem) = save_key(path_key(program), Value::from(path)) {
        notices::action_failed(problem.text());
    }
}

fn find(calls: Calls, program: ToolProgram) {
    if !calls.begin(Call::Find(program), program) {
        return;
    }
    spawn_local(async move {
        match backend::video_tool_detect(program).await {
            Ok(Some(path)) => store_path(program, path),
            Ok(None) => {
                calls.outcome(program).try_set(Some(Outcome::NotFound));
            }
            Err(error) => notices::action_failed(error),
        }
        calls.end();
    });
}

fn choose(calls: Calls, program: ToolProgram) {
    if !calls.begin(Call::Choose(program), program) {
        return;
    }
    spawn_local(async move {
        match backend::pick_file().await {
            Ok(Some(path)) => store_path(program, path),
            Ok(None) => {}
            Err(error) => notices::action_failed(error),
        }
        calls.end();
    });
}

/// Downloads the release (`Get`) or checks the app's own copy against it (`Update`);
/// both are the same call, which keeps the file when it matches already. `Get` stores
/// the copy's path; `Update` is offered only while that path is set, and never stores
/// another one.
fn get(calls: Calls, call: Call) {
    if !calls.begin(call, ToolProgram::YtDlp) {
        return;
    }
    spawn_local(async move {
        match backend::video_tool_get().await {
            Ok(ToolInstall { path, updated }) => {
                calls.installed.try_set(Some(path.clone()));
                let current = stores()
                    .settings
                    .current
                    .with_untracked(|s| s.video.tool_path.clone());
                if call == Call::Get && !calls.is_copy(&current) {
                    store_path(ToolProgram::YtDlp, path);
                }
                let outcome = if updated {
                    Outcome::Installed
                } else {
                    Outcome::UpToDate
                };
                calls.tool_outcome.try_set(Some(outcome));
                calls.installs.try_update(|n| *n = n.wrapping_add(1));
            }
            Err(error) => notices::action_failed(error),
        }
        calls.end();
    });
}

/// The yt-dlp and ffmpeg groups.
#[component]
pub fn ToolGroups() -> impl IntoView {
    let calls = Calls {
        busy: RwSignal::new(None),
        tool_outcome: RwSignal::new(None),
        ffmpeg_outcome: RwSignal::new(None),
        installs: RwSignal::new(0),
        installed: RwSignal::new(None),
    };
    calls.ask_installed();
    view! {
        <ToolGroup calls=calls/>
        <FfmpegGroup calls=calls/>
    }
}

/// A program button: its own busy label while its call runs, and disabled while any
/// call runs (or the settings are not known yet).
#[component]
fn CallButton(
    calls: Calls,
    call: Call,
    label: Key,
    busy_label: Key,
    on_press: Callback<()>,
) -> impl IntoView {
    let editable = editable();
    let mine = move || calls.busy.get() == Some(call);
    view! {
        <button
            type="button"
            class="button"
            aria-busy=move || if mine() { "true" } else { "false" }
            disabled=move || !editable.get() || calls.busy.with(Option::is_some)
            on:click=move |_| on_press.run(())
        >
            {move || t(if mine() { busy_label } else { label })}
        </button>
    }
}

/// What the last call of a group found, if anything.
#[component]
fn OutcomeLine(outcome: RwSignal<Option<Outcome>>) -> impl IntoView {
    move || {
        outcome
            .get()
            .map(|o| view! { <p class=o.class() role="status">{move || t(o.key())}</p> })
    }
}

#[component]
fn ToolGroup(calls: Calls) -> impl IntoView {
    let settings = stores().settings;
    // "Check for update" only for the app's own downloaded copy: a program the user
    // chose is never replaced; "Get yt-dlp" (with its dialog) is offered for it.
    let updatable = Memo::new(move |_| {
        let style = path_style().unwrap_or(PathStyle::Windows);
        let copy = calls.installed.get();
        settings
            .current
            .with(|s| is_installed_copy(&s.video.tool_path, copy.as_deref(), style))
    });
    let confirm = RwSignal::new(None::<ConfirmRequest>);
    let ask_get = move |()| {
        confirm.set(Some(ConfirmRequest {
            title: Key::VideoGetTitle,
            text: Key::VideoGetText,
            confirm: Key::Download,
            counts: Vec::new(),
            option: None,
            deletes: false,
            on_confirm: Arc::new(move |_| get(calls, Call::Get)),
        }));
    };
    let yt_dlp = ToolProgram::YtDlp;
    view! {
        <section class="settings-group" aria-labelledby="video-tool-title">
            <h3 class="group-title" id="video-tool-title">{move || t(Key::VideoToolTitle)}</h3>
            <TypedField
                id="video-tool-path"
                label=Key::VideoProgramPath
                value=key_text(TOOL_PATH_KEY)
                commit=text_commit(TOOL_PATH_KEY)
            />
            <div class="setting-row setting-row-toggle">
                <span class="setting-label" aria-hidden="true"></span>
                <div class="setting-control">
                    <div class="setting-line">
                        <CallButton
                            calls=calls
                            call=Call::Find(yt_dlp)
                            label=Key::VideoFindProgram
                            busy_label=Key::VideoSearching
                            on_press=Callback::new(move |()| find(calls, yt_dlp))
                        />
                        <CallButton
                            calls=calls
                            call=Call::Choose(yt_dlp)
                            label=Key::ChooseFile
                            busy_label=Key::ChooseFile
                            on_press=Callback::new(move |()| choose(calls, yt_dlp))
                        />
                        <CallButton
                            calls=calls
                            call=Call::Get
                            label=Key::VideoGetTool
                            busy_label=Key::VideoDownloading
                            on_press=Callback::new(ask_get)
                        />
                        <Show when=move || updatable.get()>
                            <CallButton
                                calls=calls
                                call=Call::Update
                                label=Key::VideoCheckUpdate
                                busy_label=Key::VideoChecking
                                on_press=Callback::new(move |()| get(calls, Call::Update))
                            />
                        </Show>
                    </div>
                    <OutcomeLine outcome=calls.tool_outcome/>
                    <VersionLine installs=calls.installs/>
                </div>
            </div>
            <ConfirmDialog request=confirm/>
        </section>
    }
}

/// "Version: …", asked of the engine again whenever the confirmed switch or path
/// changes, and after an install. Only the latest question's answer is shown.
#[component]
fn VersionLine(installs: RwSignal<u32>) -> impl IntoView {
    let settings = stores().settings;
    let watched = Memo::new(move |_| {
        settings
            .confirmed
            .with(|s| (s.video.enabled, s.video.tool_path.clone()))
    });
    let version = RwSignal::new(Version::Unknown);
    let asked = StoredValue::new(0_u64);
    Effect::new(move |_| {
        // Read, not only `track()`ed: a memo is lazy, and one that never ran has not
        // subscribed to the settings yet, so a change of them would not reach here.
        watched.with(|_| ());
        installs.track();
        let question = asked.get_value().wrapping_add(1);
        asked.set_value(question);
        spawn_local(async move {
            let answer = backend::video_tool_version().await;
            // Left the page, or a newer question is under way.
            if asked.try_get_value() != Some(question) {
                return;
            }
            match answer {
                Ok(Some(text)) => version.set(Version::Known(text)),
                Ok(None) => version.set(Version::Off),
                // Asked on every visit, so no toast: the line says it.
                Err(error) => version.set(Version::Failed(error)),
            }
        });
    });
    move || match version.get() {
        Version::Unknown => None,
        Version::Off => {
            Some(view! { <p class="field-hint">{t(Key::VideoVersionOff)}</p> }.into_any())
        }
        Version::Known(text) => Some(
            view! { <p class="field-hint">{format!("{} {text}", t(Key::VideoVersionLabel))}</p> }
                .into_any(),
        ),
        Version::Failed(reason) => Some(
            view! { <p class="field-hint" title=reason>{t(Key::VideoVersionFailed)}</p> }
                .into_any(),
        ),
    }
}

/// What the search for ffmpeg on this computer found, while no path is set.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Search {
    /// A path is set (nothing is looked for), or no answer yet or none to be had.
    NotShown,
    Found(String),
    NoneFound,
}

/// Under the ffmpeg field: that an empty field means ffmpeg is looked for on this
/// computer, and, while it is empty in the engine's settings, what that search finds
/// (the same search on the same PATH as the engine's). Asked again whenever the
/// confirmed path changes; only the latest question's answer is shown.
#[component]
fn FfmpegSearchLine() -> impl IntoView {
    let settings = stores().settings;
    let looked_for = Memo::new(move |_| settings.confirmed.with(|s| ffmpeg_looked_for(&s.video)));
    let search = RwSignal::new(Search::NotShown);
    let asked = StoredValue::new(0_u64);
    Effect::new(move |_| {
        // Read, not only tracked: see `VersionLine`.
        let empty = looked_for.get();
        let question = asked.get_value().wrapping_add(1);
        asked.set_value(question);
        if !empty {
            search.set(Search::NotShown);
            return;
        }
        spawn_local(async move {
            let answer = backend::video_tool_detect(ToolProgram::Ffmpeg).await;
            // Left the page, or a newer question is under way.
            if asked.try_get_value() != Some(question) {
                return;
            }
            search.set(match answer {
                Ok(Some(path)) => Search::Found(path),
                Ok(None) => Search::NoneFound,
                // Not asked for by the user, so no toast: nothing is claimed instead.
                Err(_) => Search::NotShown,
            });
        });
    });
    view! {
        <p class="field-hint">{move || t(Key::FfmpegSearchNote)}</p>
        {move || match search.get() {
            Search::NotShown => None,
            Search::Found(path) => Some(
                view! { <p class="row-status" role="status">{format!("{} {path}", t(Key::FfmpegFoundLabel))}</p> }
                    .into_any(),
            ),
            Search::NoneFound => Some(
                view! { <p class="field-hint" role="status">{t(Key::FfmpegNoneFound)}</p> }
                    .into_any(),
            ),
        }}
    }
}

#[component]
fn FfmpegGroup(calls: Calls) -> impl IntoView {
    let ffmpeg = ToolProgram::Ffmpeg;
    view! {
        <section class="settings-group" aria-labelledby="video-ffmpeg-title">
            <h3 class="group-title" id="video-ffmpeg-title">{move || t(Key::FfmpegTitle)}</h3>
            <TypedField
                id="video-ffmpeg-path"
                label=Key::VideoProgramPath
                value=key_text(FFMPEG_PATH_KEY)
                commit=text_commit(FFMPEG_PATH_KEY)
            />
            <div class="setting-row setting-row-toggle">
                <span class="setting-label" aria-hidden="true"></span>
                <div class="setting-control">
                    <div class="setting-line">
                        <CallButton
                            calls=calls
                            call=Call::Find(ffmpeg)
                            label=Key::VideoFindProgram
                            busy_label=Key::VideoSearching
                            on_press=Callback::new(move |()| find(calls, ffmpeg))
                        />
                        <CallButton
                            calls=calls
                            call=Call::Choose(ffmpeg)
                            label=Key::ChooseFile
                            busy_label=Key::ChooseFile
                            on_press=Callback::new(move |()| choose(calls, ffmpeg))
                        />
                    </div>
                    <OutcomeLine outcome=calls.ffmpeg_outcome/>
                    <FfmpegSearchLine/>
                </div>
            </div>
        </section>
    }
}
