//! English texts. No wildcard arm: a new `Key` must be translated here to compile.

use super::Key;

pub fn text(key: Key) -> &'static str {
    match key {
        Key::AppName => "Ferrofetch",
        Key::Loading => "Loading your lists…",
        Key::LoadFailedTitle => "Your lists could not be loaded",
        Key::LoadFailedHint => "The download engine did not answer. Try again; if it keeps failing, restart Ferrofetch.",
        Key::Retry => "Try again",

        Key::ToolbarLabel => "Toolbar",
        Key::RunGroupLabel => "Run downloads",
        Key::Start => "Start downloads",
        Key::Pause => "Pause downloads",
        Key::Resume => "Resume downloads",
        Key::Stop => "Stop downloads",
        Key::StopAfterCurrent => "Stop after the running downloads",
        Key::AddLinks => "Add links",
        Key::ClipboardWatch => "Watch the clipboard for links",
        Key::SearchLabel => "Search the lists",
        Key::SearchPlaceholder => "Search names and hosts",
        Key::SpeedLimit => "Speed limit",
        Key::SpeedLimitNotSet => "not set",
        Key::Theme => "Theme",
        Key::ThemeDark => "Dark",
        Key::ThemeLight => "Light",
        Key::ThemeSystem => "Like Windows",

        Key::TabsLabel => "Lists and settings",
        Key::TabDownloads => "Downloads",
        Key::TabGrabber => "Link Grabber",
        Key::TabSettings => "Settings",
        Key::GrabberBadgeLabel => "links in the Link Grabber",

        Key::StatusBarLabel => "Transfer status",
        Key::StatusSpeed => "Speed",
        Key::StatusRunning => "Running",
        Key::StatusQueued => "Queued",
        Key::StatusLeft => "Left",
        Key::StatusEta => "Done in",
        Key::SpeedGraphLabel => "Total speed over the last minute",
        Key::RunStopped => "Stopped",
        Key::RunRunning => "Downloading",
        Key::RunPaused => "Paused",
        Key::RunStoppingAfterCurrent => "Stopping after current",

        Key::DownloadsEmptyTitle => "Nothing to download yet",
        Key::DownloadsEmptyHint => {
            "Add links, check them in the Link Grabber, then move them here to download."
        }
        Key::GrabberEmptyTitle => "The Link Grabber is empty",
        Key::GrabberEmptyHint => {
            "Paste links or turn on clipboard watch. New links are checked here first."
        }
        Key::SummaryPackages => "Packages",
        Key::SummaryLinks => "Links",
        Key::SummaryHint => "The detailed list appears here.",

        Key::SettingsAppearance => "Appearance",
        Key::SettingsLanguage => "Language",
        Key::SettingsDensity => "Density",
        Key::DensityCompact => "Compact",
        Key::DensityComfortable => "Comfortable",
        Key::LanguageEnglish => "English",
        Key::LanguageGerman => "Deutsch",

        Key::AddLinksTitle => "Add links",
        Key::AddLinksLabel => "Links, or any text that contains links",
        Key::AddLinksSubmit => "Add to Link Grabber",

        Key::PromptFileExistsTitle => "The file already exists",
        Key::PromptFileExistsBody => "A file with this name is already in the folder:",
        Key::PromptPasswordTitle => "Archive password needed",
        Key::PromptPasswordBody => "None of the known passwords opens this archive:",
        Key::PromptPasswordLabel => "Password",
        Key::PromptPluginTitle => "The download needs an answer",
        Key::PromptPluginLabel => "Your answer",
        Key::PromptMoreWaiting => "More questions waiting",
        Key::Overwrite => "Overwrite",
        Key::Skip => "Skip",
        Key::Rename => "Rename",
        Key::Cancel => "Cancel",
        Key::Ok => "OK",

        Key::NotificationsLabel => "Notifications",
        Key::NoticePackageFinished => "Package finished",
        Key::NoticePackageFailed => "Package failed",
        Key::NoticeAllFinished => "All downloads finished",
        Key::NoticeWarning => "Not done",
        Key::ActionFailed => "Action failed",
        Key::SettingsNotSaved => "Your settings change was not saved: the settings kept changing. Try again.",
        Key::Dismiss => "Dismiss",
        Key::MoreNotifications => "More notifications waiting",
        Key::StartupWarningsTitle => "Some things could not be loaded at start",
    }
}
