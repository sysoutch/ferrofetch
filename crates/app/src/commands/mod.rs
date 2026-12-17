//! The commands the front end can call, and the one table both the Tauri handler and
//! the test of the command list are built from.

mod control;
mod folders;
mod lists;
mod on_finish;
mod prompts;
mod settings;
mod system;
mod video;

/// Lists the commands once and expands to both the names (`REGISTERED`) and the Tauri
/// invoke handler, so a command cannot be in one and not the other.
macro_rules! command_table {
    ($($module:ident :: $name:ident),* $(,)?) => {
        /// Names of every command the handler answers.
        pub const REGISTERED: &[&str] = &[$(stringify!($name)),*];

        /// The handler for `Builder::invoke_handler`.
        pub fn handler() -> impl Fn(tauri::ipc::Invoke) -> bool + Send + Sync + 'static {
            tauri::generate_handler![$($module::$name),*]
        }
    };
}

command_table! {
    lists::snapshot,
    lists::add_links,
    lists::confirm,
    lists::scan_page,
    lists::scan_deeper,
    lists::cancel_scan,
    lists::download_anyway,
    lists::recheck,
    lists::remove,
    lists::set_enabled,
    lists::set_priority,
    lists::move_items,
    lists::sort_list,
    lists::update_package,
    lists::update_link,
    lists::merge_packages,
    lists::split_to_new_package,
    lists::extract_now,
    control::start,
    control::stop,
    control::set_paused,
    control::stop_after_current,
    control::force_start,
    control::stop_items,
    control::reset,
    control::retry,
    settings::update_settings,
    settings::set_login,
    settings::remove_login,
    settings::set_proxy_password,
    prompts::answer_prompt,
    on_finish::cancel_on_finish,
    system::app_info,
    system::copy_text,
    system::open_folder,
    system::open_file,
    system::pick_folder,
    system::pick_file,
    video::video_tool_detect,
    video::video_tool_version,
    video::video_tool_get,
    video::video_tool_installed,
}

#[cfg(test)]
mod tests {
    use super::REGISTERED;
    use ferrofetch_shared::COMMAND_NAMES;

    /// The engine's source: every public method is a command unless listed below.
    const ENGINE_SOURCE: &str = include_str!("../../../core/src/engine.rs");

    /// Public `Engine` items that are not commands: they build or end the engine, or
    /// hand out the event receiver, or exist for the engine's own tests.
    const NOT_COMMANDS: &[&str] = &[
        "open",
        "subscribe",
        "shutdown",
        "abort_for_tests",
        "fail_list_saves_for_tests",
        // The shell's own requests (the video tool's download) go out with it.
        "http_client",
    ];

    /// What the shell offers beyond the engine.
    const SHELL_COMMANDS: &[&str] = &[
        "app_info",
        "cancel_on_finish",
        "copy_text",
        "open_file",
        "open_folder",
        "pick_file",
        "pick_folder",
        "video_tool_detect",
        "video_tool_get",
        "video_tool_installed",
        "video_tool_version",
    ];

    fn engine_methods() -> Vec<String> {
        ENGINE_SOURCE
            .lines()
            .filter_map(|line| {
                let rest = line.trim_start().strip_prefix("pub ")?;
                let rest = rest.strip_prefix("async ").unwrap_or(rest);
                let name = rest.strip_prefix("fn ")?;
                let end = name.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
                Some(name[..end].to_string())
            })
            .filter(|n| !NOT_COMMANDS.contains(&n.as_str()))
            .collect()
    }

    #[test]
    fn command_list_matches_engine() {
        // The handler is generated from the same table `REGISTERED` comes from.
        let mut registered: Vec<&str> = REGISTERED.to_vec();
        registered.sort_unstable();
        assert_eq!(
            registered, COMMAND_NAMES,
            "registered handler vs shared command list"
        );

        // And the list is the engine's real public API plus the shell's own commands.
        let mut expected: Vec<String> = engine_methods();
        expected.extend(SHELL_COMMANDS.iter().map(|s| s.to_string()));
        expected.sort_unstable();
        assert_eq!(
            expected, COMMAND_NAMES,
            "engine methods + shell commands vs shared list"
        );
    }

    #[test]
    fn the_engine_source_scan_finds_the_methods() {
        // Guards the scan itself: if the file moved or its style changed it would
        // otherwise pass by finding nothing.
        let methods = engine_methods();
        assert!(methods.len() >= 25, "found only {methods:?}");
        assert!(methods.iter().any(|m| m == "snapshot"));
    }
}
