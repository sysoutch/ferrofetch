//! German texts. No wildcard arm: a new `Key` must be translated here to compile.

use super::Key;

pub fn text(key: Key) -> &'static str {
    match key {
        Key::AppName => "Ferrofetch",
        Key::Loading => "Listen werden geladen…",
        Key::LoadFailedTitle => "Ihre Listen konnten nicht geladen werden",
        Key::LoadFailedHint => "Die Download-Engine hat nicht geantwortet. Versuchen Sie es erneut; scheitert es weiter, starten Sie Ferrofetch neu.",
        Key::Retry => "Erneut versuchen",

        Key::ToolbarLabel => "Werkzeugleiste",
        Key::RunGroupLabel => "Downloads steuern",
        Key::Start => "Downloads starten",
        Key::Pause => "Downloads pausieren",
        Key::Resume => "Downloads fortsetzen",
        Key::Stop => "Downloads stoppen",
        Key::StopAfterCurrent => "Nach den laufenden Downloads stoppen",
        Key::AddLinks => "Links hinzufügen",
        Key::ClipboardWatch => "Zwischenablage auf Links überwachen",
        Key::SearchLabel => "Listen durchsuchen",
        Key::SearchPlaceholder => "Namen und Hosts suchen",
        Key::SpeedLimit => "Tempolimit",
        Key::SpeedLimitNotSet => "nicht gesetzt",
        Key::Theme => "Farbschema",
        Key::ThemeDark => "Dunkel",
        Key::ThemeLight => "Hell",
        Key::ThemeSystem => "Wie Windows",

        Key::TabsLabel => "Listen und Einstellungen",
        Key::TabDownloads => "Downloads",
        Key::TabGrabber => "Linksammler",
        Key::TabSettings => "Einstellungen",
        Key::GrabberBadgeLabel => "Links im Linksammler",

        Key::StatusBarLabel => "Übertragungsstatus",
        Key::StatusSpeed => "Tempo",
        Key::StatusRunning => "Aktiv",
        Key::StatusQueued => "Wartend",
        Key::StatusLeft => "Offen",
        Key::StatusEta => "Fertig in",
        Key::SpeedGraphLabel => "Gesamttempo der letzten Minute",
        Key::RunStopped => "Gestoppt",
        Key::RunRunning => "Lädt herunter",
        Key::RunPaused => "Pausiert",
        Key::RunStoppingAfterCurrent => "Stoppt nach den laufenden",

        Key::DownloadsEmptyTitle => "Noch nichts herunterzuladen",
        Key::DownloadsEmptyHint => {
            "Links hinzufügen, im Linksammler prüfen und dann zum Herunterladen hierher verschieben."
        }
        Key::GrabberEmptyTitle => "Der Linksammler ist leer",
        Key::GrabberEmptyHint => {
            "Links einfügen oder die Zwischenablage überwachen. Neue Links werden zuerst hier geprüft."
        }
        Key::SummaryPackages => "Pakete",
        Key::SummaryLinks => "Links",
        Key::SummaryHint => "Hier erscheint die ausführliche Liste.",

        Key::SettingsAppearance => "Darstellung",
        Key::SettingsLanguage => "Sprache",
        Key::SettingsDensity => "Dichte",
        Key::DensityCompact => "Kompakt",
        Key::DensityComfortable => "Komfortabel",
        Key::LanguageEnglish => "English",
        Key::LanguageGerman => "Deutsch",

        Key::AddLinksTitle => "Links hinzufügen",
        Key::AddLinksLabel => "Links oder beliebiger Text mit Links",
        Key::AddLinksSubmit => "Zum Linksammler hinzufügen",

        Key::PromptFileExistsTitle => "Die Datei gibt es schon",
        Key::PromptFileExistsBody => "Im Ordner liegt bereits eine Datei mit diesem Namen:",
        Key::PromptPasswordTitle => "Archivpasswort nötig",
        Key::PromptPasswordBody => "Keines der bekannten Passwörter öffnet dieses Archiv:",
        Key::PromptPasswordLabel => "Passwort",
        Key::PromptPluginLabel => "Ihre Antwort",
        Key::PromptPluginTitle => "Der Download braucht eine Antwort",
        Key::PromptMoreWaiting => "Weitere Fragen warten",
        Key::Overwrite => "Überschreiben",
        Key::Skip => "Überspringen",
        Key::Rename => "Umbenennen",
        Key::Cancel => "Abbrechen",
        Key::Ok => "OK",

        Key::NotificationsLabel => "Benachrichtigungen",
        Key::NoticePackageFinished => "Paket fertig",
        Key::NoticePackageFailed => "Paket fehlgeschlagen",
        Key::NoticeAllFinished => "Alle Downloads fertig",
        Key::NoticeWarning => "Nicht ausgeführt",
        Key::ActionFailed => "Aktion fehlgeschlagen",
        Key::SettingsNotSaved => "Ihre Änderung wurde nicht gespeichert: Die Einstellungen änderten sich laufend. Bitte erneut versuchen.",
        Key::Dismiss => "Ausblenden",
        Key::MoreNotifications => "Weitere Benachrichtigungen warten",
        Key::StartupWarningsTitle => "Beim Start konnte nicht alles geladen werden",
    }
}
