//! One typed function per shell command, with the argument names the shell declares,
//! so no component builds an argument object by hand.

// The list views, dialogs and settings pages of later tasks call most of these; this
// task's frame uses only a few, and the full set belongs together.
#![allow(dead_code)]

use ferrofetch_shared::{
    AddLinksRequest, AppInfo, LinkId, LinkPatch, ListKind, MoveTarget, PackagePatch, Priority,
    PromptAnswer, RemoveMode, Selection, Settings, Snapshot, ToolInstall, ToolProgram,
};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::backend;

async fn invoke<T: DeserializeOwned>(cmd: &'static str, args: Value) -> Result<T, String> {
    let value = backend().call(cmd, args).await?;
    // Never serde's message or the value: both can quote what the answer holds, and a
    // snapshot's settings carry archive passwords.
    serde_json::from_value(value).map_err(|_| format!("The answer to `{cmd}` could not be read."))
}

// Lists

pub async fn snapshot() -> Result<Snapshot, String> {
    invoke("snapshot", Value::Null).await
}

pub async fn add_links(req: AddLinksRequest) -> Result<(), String> {
    invoke("add_links", json!({ "req": req })).await
}

pub async fn confirm(sel: Selection) -> Result<(), String> {
    invoke("confirm", json!({ "sel": sel })).await
}

pub async fn scan_page(link: LinkId) -> Result<(), String> {
    invoke("scan_page", json!({ "link": link })).await
}

pub async fn scan_deeper(link: LinkId, depth: u8, other_sites: bool) -> Result<(), String> {
    invoke(
        "scan_deeper",
        json!({ "link": link, "depth": depth, "other_sites": other_sites }),
    )
    .await
}

pub async fn cancel_scan(link: LinkId) -> Result<(), String> {
    invoke("cancel_scan", json!({ "link": link })).await
}

pub async fn download_anyway(link: LinkId) -> Result<(), String> {
    invoke("download_anyway", json!({ "link": link })).await
}

pub async fn recheck(sel: Selection) -> Result<(), String> {
    invoke("recheck", json!({ "sel": sel })).await
}

pub async fn remove(sel: Selection, mode: RemoveMode) -> Result<(), String> {
    invoke("remove", json!({ "sel": sel, "mode": mode })).await
}

pub async fn set_enabled(sel: Selection, enabled: bool) -> Result<(), String> {
    invoke("set_enabled", json!({ "sel": sel, "enabled": enabled })).await
}

pub async fn set_priority(sel: Selection, p: Priority) -> Result<(), String> {
    invoke("set_priority", json!({ "sel": sel, "p": p })).await
}

pub async fn move_items(sel: Selection, to: MoveTarget) -> Result<(), String> {
    invoke("move_items", json!({ "sel": sel, "to": to })).await
}

pub async fn sort_list(list: ListKind, column: String, ascending: bool) -> Result<(), String> {
    invoke(
        "sort_list",
        json!({ "list": list, "column": column, "ascending": ascending }),
    )
    .await
}

pub async fn update_package(p: PackagePatch) -> Result<(), String> {
    invoke("update_package", json!({ "p": p })).await
}

pub async fn update_link(p: LinkPatch) -> Result<(), String> {
    invoke("update_link", json!({ "p": p })).await
}

pub async fn merge_packages(sel: Selection, name: String) -> Result<(), String> {
    invoke("merge_packages", json!({ "sel": sel, "name": name })).await
}

pub async fn split_to_new_package(links: Vec<LinkId>, name: String) -> Result<(), String> {
    invoke(
        "split_to_new_package",
        json!({ "links": links, "name": name }),
    )
    .await
}

pub async fn extract_now(sel: Selection) -> Result<(), String> {
    invoke("extract_now", json!({ "sel": sel })).await
}

// Run control

pub async fn start() -> Result<(), String> {
    invoke("start", Value::Null).await
}

pub async fn stop() -> Result<(), String> {
    invoke("stop", Value::Null).await
}

pub async fn set_paused(paused: bool) -> Result<(), String> {
    invoke("set_paused", json!({ "paused": paused })).await
}

pub async fn stop_after_current(on: bool) -> Result<(), String> {
    invoke("stop_after_current", json!({ "on": on })).await
}

pub async fn force_start(sel: Selection) -> Result<(), String> {
    invoke("force_start", json!({ "sel": sel })).await
}

pub async fn stop_items(sel: Selection) -> Result<(), String> {
    invoke("stop_items", json!({ "sel": sel })).await
}

pub async fn reset(sel: Selection) -> Result<(), String> {
    invoke("reset", json!({ "sel": sel })).await
}

pub async fn retry(sel: Selection) -> Result<(), String> {
    invoke("retry", json!({ "sel": sel })).await
}

// Settings and logins

pub async fn update_settings(s: Settings) -> Result<(), String> {
    invoke("update_settings", json!({ "s": s })).await
}

pub async fn set_login(host: String, user: String, password: String) -> Result<(), String> {
    invoke(
        "set_login",
        json!({ "host": host, "user": user, "password": password }),
    )
    .await
}

pub async fn remove_login(host: String) -> Result<(), String> {
    invoke("remove_login", json!({ "host": host })).await
}

/// `password: None` deletes the stored password of the proxy at `host:port`.
pub async fn set_proxy_password(
    host: String,
    port: u16,
    password: Option<String>,
) -> Result<(), String> {
    invoke(
        "set_proxy_password",
        json!({ "host": host, "port": port, "password": password }),
    )
    .await
}

// Prompts

pub async fn answer_prompt(id: u64, answer: PromptAnswer) -> Result<(), String> {
    invoke("answer_prompt", json!({ "id": id, "answer": answer })).await
}

// The machine

pub async fn app_info() -> Result<AppInfo, String> {
    invoke("app_info", Value::Null).await
}

pub async fn open_folder(path: String) -> Result<(), String> {
    invoke("open_folder", json!({ "path": path })).await
}

pub async fn open_file(link: LinkId) -> Result<(), String> {
    invoke("open_file", json!({ "link": link })).await
}

pub async fn pick_folder() -> Result<Option<String>, String> {
    invoke("pick_folder", Value::Null).await
}

pub async fn pick_file() -> Result<Option<String>, String> {
    invoke("pick_file", Value::Null).await
}

/// Puts `text` on the clipboard as the app's own (the clipboard watcher skips it).
pub async fn copy_text(text: String) -> Result<(), String> {
    invoke("copy_text", json!({ "text": text })).await
}

// The video tool

/// Where `program` is on the PATH, if anywhere.
pub async fn video_tool_detect(program: ToolProgram) -> Result<Option<String>, String> {
    invoke("video_tool_detect", json!({ "program": program })).await
}

/// The version of the tool in the engine's settings; `None` while the switch is off or
/// no tool is set.
pub async fn video_tool_version() -> Result<Option<String>, String> {
    invoke("video_tool_version", Value::Null).await
}

/// Downloads (or checks) the tool's latest release; the settings stay as they are.
pub async fn video_tool_get() -> Result<ToolInstall, String> {
    invoke("video_tool_get", Value::Null).await
}

/// Where the app's own downloaded copy of the tool is, if there is one.
pub async fn video_tool_installed() -> Result<Option<String>, String> {
    invoke("video_tool_installed", Value::Null).await
}

// When finished

/// Cancels the when-finished countdown (and closes its dialog).
pub async fn cancel_on_finish() -> Result<(), String> {
    invoke("cancel_on_finish", Value::Null).await
}
