//! Every user-facing text. Components ask `t(Key::…)`; each language file matches every
//! `Key` variant without a wildcard, so a missing translation does not compile.

mod de;
mod en;

use std::cell::Cell;

use ferrofetch_shared::Language;
use leptos::prelude::*;

/// One text in the interface.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    AppName,
    Loading,
    LoadFailedTitle,
    LoadFailedHint,
    Retry,

    // Toolbar
    ToolbarLabel,
    RunGroupLabel,
    Start,
    Pause,
    Resume,
    Stop,
    StopAfterCurrent,
    AddLinks,
    ClipboardWatch,
    SearchLabel,
    SearchPlaceholder,
    SpeedLimit,
    SpeedLimitNotSet,
    Theme,
    ThemeDark,
    ThemeLight,
    ThemeSystem,

    // Tabs
    TabsLabel,
    TabDownloads,
    TabGrabber,
    TabSettings,
    GrabberBadgeLabel,

    // Status bar
    StatusBarLabel,
    StatusSpeed,
    StatusRunning,
    StatusQueued,
    StatusLeft,
    StatusEta,
    SpeedGraphLabel,
    RunStopped,
    RunRunning,
    RunPaused,
    RunStoppingAfterCurrent,

    // List placeholders
    DownloadsEmptyTitle,
    DownloadsEmptyHint,
    GrabberEmptyTitle,
    GrabberEmptyHint,
    SummaryPackages,
    SummaryLinks,

    // Settings placeholder
    SettingsAppearance,
    SettingsLanguage,
    SettingsDensity,
    DensityCompact,
    DensityComfortable,
    LanguageEnglish,
    LanguageGerman,

    // Add links
    AddLinksTitle,
    AddLinksLabel,
    AddLinksSubmit,

    // Prompts
    PromptFileExistsTitle,
    PromptFileExistsBody,
    PromptPasswordTitle,
    PromptPasswordBody,
    PromptPasswordLabel,
    PromptPluginTitle,
    PromptPluginLabel,
    PromptMoreWaiting,
    Overwrite,
    Skip,
    Rename,
    Cancel,
    Ok,

    // Notices
    NotificationsLabel,
    NoticePackageFinished,
    NoticePackageFailed,
    NoticeAllFinished,
    NoticeWarning,
    ActionFailed,
    SettingsNotSaved,
    Dismiss,
    MoreNotifications,
    StartupWarningsTitle,

    // Lists: the table
    DownloadsTableLabel,
    ColName,
    ColSize,
    ColLoaded,
    ColHost,
    ColStatus,
    ColSpeed,
    ColEta,
    ColConnections,
    ColPriority,
    ColSaveTo,
    ColAdded,
    ColFinished,
    ColComment,
    Columns,
    Expand,
    Collapse,
    RenameLabel,
    PriorityHighest,
    PriorityHigher,
    PriorityDefault,
    PriorityLower,
    PriorityLowest,

    // Lists: status texts
    LinkQueued,
    LinkChecking,
    LinkDownloading,
    LinkWaiting,
    LinkNeedsInput,
    LinkFinished,
    LinkFailed,
    LinkSkipped,
    LinkOffline,
    LinkStopped,
    LinkDisabled,
    PackageExtracting,
    PackageExtracted,
    PackageExtractFailed,
    PackageNeedsPassword,

    // Lists: the context menu
    ActionsMenuLabel,
    MenuForceStart,
    MenuStop,
    MenuEnable,
    MenuDisable,
    MenuPriority,
    MenuMoveTop,
    MenuMoveUp,
    MenuMoveDown,
    MenuMoveBottom,
    MenuOpenFile,
    MenuOpenFolder,
    MenuRename,
    MenuReset,
    MenuRetry,
    MenuCopyUrl,
    MenuMerge,
    MenuSplit,
    MenuExtractNow,
    MenuRemoveListOnly,
    MenuRemoveWithFiles,
    MenuRemoveFinished,
    MenuRemoveFailed,
    MenuRemoveDisabled,
    UrlCopied,

    // Lists: properties
    Properties,
    PropsNothing,
    PropsSelected,
    PropName,
    PropSaveTo,
    PropChooseFolder,
    PropPassword,
    PropShowPassword,
    PropHidePassword,
    PropComment,
    PropPriority,
    PropAutoExtract,
    PropUrl,
    PropCopy,
    Mixed,

    // Lists: removing
    ConfirmRemoveTitle,
    ConfirmRemoveText,
    ConfirmDeleteFiles,
    ConfirmRemoveListOnly,
    ConfirmRemoveAndDelete,
    ConfirmRemoveFilesText,
    ConfirmResetTitle,
    ConfirmResetText,
    ConfirmReset,
    ConfirmResetLinks,

    // The Link Grabber
    GrabberTableLabel,
    GrabberActionsLabel,
    GrabberAddAll,
    GrabberAddSelected,
    GrabberStartAll,
    GrabberClearList,
    GrabberAddShown,
    GrabberStartShown,
    GrabberClearShown,
    DropNotText,
    DropWhileDialog,
    DropNothingUsable,
    GrabberAddAllHint,
    GrabberStartAllHint,
    QuickFiltersLabel,
    FilterHosts,
    FilterTypes,
    FilterAvailability,
    FilterShowAll,
    FilterNothingShown,
    TypeArchive,
    TypeVideo,
    TypeAudio,
    TypeImage,
    TypeDocument,
    TypeExecutable,
    TypeDiskImage,
    TypeOther,
    ColAvailability,
    AvailOnline,
    AvailOffline,
    AvailWebPage,
    AvailUnsupported,
    AvailUnknown,
    MenuAddToDownloads,
    MenuAddAndStart,
    MenuCheckAgain,
    MenuScanPage,
    MenuDownloadAnyway,
    MenuSetSaveFolder,
    MenuSetPassword,
    MenuRemoveOffline,
    ConfirmRemoveGrabberText,
    NoticeStayedBehind,
    StayedOffline,
    StayedWebPage,
    StayedUnsupported,
    StayedChecking,
    AddLinksFound,
    AddLinksSaveTo,
    AddLinksRecent,
    AddLinksPackageName,
    AddLinksPackageNameHint,
    AddLinksExtract,
    ExtractAsSettings,
    ExtractYes,
    ExtractNo,
    AddLinksAutoStart,
    AddLinksDiscardText,
    AddLinksDiscard,
    AddLinksKeepEditing,
    DropHint,
    DropReadFailed,
    PromptRememberAnswer,
    PromptPasswordWrong,
    NoticeSessionAnswerUsed,
    AskEachTime,
    SetPasswordTitle,
    SetPasswordText,
}

thread_local! {
    /// The language in force, set from `Settings.appearance` by the settings store.
    /// A thread-local (not context) so `t` also works in event handlers, which run
    /// outside any reactive owner.
    static LANGUAGE: Cell<Option<RwSignal<Language>>> = const { Cell::new(None) };
}

/// Creates the language signal once, at start, under the root owner.
pub fn init(language: Language) -> RwSignal<Language> {
    let signal = RwSignal::new(language);
    LANGUAGE.with(|cell| cell.set(Some(signal)));
    signal
}

/// The current language; tracked, so a view that calls `t` follows a switch.
pub fn language() -> Language {
    LANGUAGE
        .with(Cell::get)
        .and_then(|signal| signal.try_get())
        .unwrap_or_default()
}

/// Switches every text at once, without a reload.
pub fn set_language(language: Language) {
    if let Some(signal) = LANGUAGE.with(Cell::get) {
        if signal.get_untracked() != language {
            signal.set(language);
        }
    }
}

/// The text for `key` in the current language.
pub fn t(key: Key) -> &'static str {
    match language() {
        Language::En => en::text(key),
        Language::De => de::text(key),
    }
}

/// The `lang` attribute value for the document.
pub fn lang_tag(language: Language) -> &'static str {
    match language {
        Language::En => "en",
        Language::De => "de",
    }
}
