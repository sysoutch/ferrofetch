//! The interface's icons, drawn for Ferrofetch on a 16-unit grid with 1.5-unit
//! strokes in the current text colour. Decorative: the control carries the label.

use leptos::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconName {
    Start,
    Pause,
    Stop,
    StopAfterCurrent,
    Add,
    Clipboard,
    Search,
    SpeedLimit,
    ThemeDark,
    ThemeLight,
    ThemeSystem,
    Close,
    Downloads,
    Grabber,
    Settings,
    Success,
    Error,
    Warning,
    /// Points right; turned down by CSS when its package is open.
    Chevron,
    Columns,
    Eye,
    /// A web page: a globe.
    Globe,
    /// Not supported: a circle struck through.
    Blocked,
    /// Not known yet: a question mark in a circle.
    Question,
    /// Being checked: an hourglass.
    Hourglass,
    /// The quick filters: a funnel.
    Funnel,
    /// Move up in a list.
    ArrowUp,
    /// Move down in a list.
    ArrowDown,
    /// The place to grab a row to drag it: two columns of dots.
    Grip,
    /// Edit: a pencil.
    Edit,
    /// Duplicate: two sheets.
    Duplicate,
    /// Remove: a bin.
    Trash,
}

/// Path data per icon. Filled shapes say so with `F:`; everything else is stroked.
fn shapes(name: IconName) -> &'static [&'static str] {
    match name {
        IconName::Start => &["F:M5 3.2v9.6L12.6 8z"],
        IconName::Pause => &["F:M4 3h3v10H4zM9 3h3v10H9z"],
        IconName::Stop => &["F:M3.5 3.5h9v9h-9z"],
        // Play into a wall: run what is running, then stop.
        IconName::StopAfterCurrent => &["F:M2.5 3.2v9.6L9.5 8z", "F:M11 3h2.5v10H11z"],
        IconName::Add => &["M8 3v10M3 8h10"],
        IconName::Clipboard => &[
            "M5.5 3H4a1 1 0 0 0-1 1v9.5a1 1 0 0 0 1 1h8a1 1 0 0 0 1-1V4a1 1 0 0 0-1-1h-1.5",
            "M6 2h4v2.2H6z",
            "M6 9.5l1.6 1.6L10.5 8",
        ],
        IconName::Search => &["M7 2.8a4.2 4.2 0 1 0 0 8.4a4.2 4.2 0 1 0 0-8.4z", "M10.2 10.2l3.3 3.3"],
        // A dial with its needle held back.
        IconName::SpeedLimit => &["M2.6 11.5a5.6 5.6 0 1 1 10.8 0", "M8 10.2l-2.4-3.4", "M2.5 13.5h11"],
        IconName::ThemeDark => &["M12.8 9.6A5.2 5.2 0 0 1 6.4 3.2a5.2 5.2 0 1 0 6.4 6.4z"],
        IconName::ThemeLight => &[
            "M8 5.3a2.7 2.7 0 1 0 0 5.4a2.7 2.7 0 1 0 0-5.4z",
            "M8 1.5v1.6M8 12.9v1.6M1.5 8h1.6M12.9 8h1.6M3.4 3.4l1.1 1.1M11.5 11.5l1.1 1.1M3.4 12.6l1.1-1.1M11.5 4.5l1.1-1.1",
        ],
        IconName::ThemeSystem => &[
            "M8 2.5a5.5 5.5 0 1 0 0 11a5.5 5.5 0 1 0 0-11z",
            "F:M8 2.5a5.5 5.5 0 0 1 0 11z",
        ],
        IconName::Close => &["M4 4l8 8M12 4l-8 8"],
        // The mark's arrow dropping into a tray.
        IconName::Downloads => &["M8 2v7.5M4.8 6.6L8 9.8l3.2-3.2", "M2.5 10v3.5h11V10"],
        // A horseshoe magnet: the grabber pulls links in.
        IconName::Grabber => &["M3.5 2.5v5.5a4.5 4.5 0 0 0 9 0V2.5", "M3.5 5h2.6M9.9 5h2.6", "M6.1 2.5v5.5a1.9 1.9 0 0 0 3.8 0V2.5"],
        IconName::Settings => &[
            "M2.5 4h11M2.5 8h11M2.5 12h11",
            "F:M5 2.6h1.8v2.8H5zM9.4 6.6h1.8v2.8H9.4zM4 10.6h1.8v2.8H4z",
        ],
        IconName::Success => &["M8 1.8a6.2 6.2 0 1 0 0 12.4a6.2 6.2 0 1 0 0-12.4z", "M5.2 8.2l1.9 1.9 3.7-3.9"],
        IconName::Error => &["M8 1.8a6.2 6.2 0 1 0 0 12.4a6.2 6.2 0 1 0 0-12.4z", "M5.8 5.8l4.4 4.4M10.2 5.8l-4.4 4.4"],
        IconName::Warning => &["M8 2.2L14.2 13H1.8z", "M8 6.4v3.2", "M8 11.2v.3"],
        IconName::Chevron => &["M6 3.8L10.2 8L6 12.2"],
        // Three columns of a table under a header rule.
        IconName::Columns => &["M2.5 3h11v10h-11z", "M2.5 5.8h11", "M6.2 5.8V13M9.8 5.8V13"],
        IconName::Globe => &[
            "M8 1.8a6.2 6.2 0 1 0 0 12.4a6.2 6.2 0 1 0 0-12.4z",
            "M1.8 8h12.4",
            "M8 1.8c-1.8 1.9-2.7 4-2.7 6.2s.9 4.3 2.7 6.2M8 1.8c1.8 1.9 2.7 4 2.7 6.2s-.9 4.3-2.7 6.2",
        ],
        IconName::Blocked => &["M8 1.8a6.2 6.2 0 1 0 0 12.4a6.2 6.2 0 1 0 0-12.4z", "M3.6 12.4l8.8-8.8"],
        IconName::Question => &[
            "M8 1.8a6.2 6.2 0 1 0 0 12.4a6.2 6.2 0 1 0 0-12.4z",
            "M6.2 6.3a1.9 1.9 0 1 1 2.6 1.8c-.5.2-.8.6-.8 1.1v.4",
            "M8 11.4v.3",
        ],
        IconName::Hourglass => &["M4.5 2h7M4.5 14h7", "M5.2 2c0 3.2 5.6 3.4 5.6 6s-5.6 2.8-5.6 6M10.8 2c0 3.2-5.6 3.4-5.6 6s5.6 2.8 5.6 6"],
        IconName::Funnel => &["M2.2 3h11.6L9.2 8.6v4.6l-2.4-1.2V8.6z"],
        IconName::ArrowUp => &["M8 13V3.5M4 7.3L8 3.3l4 4"],
        IconName::ArrowDown => &["M8 3v9.5M4 8.7l4 4 4-4"],
        IconName::Grip => &[
            "F:M5.2 3.2h1.6v1.6H5.2zM9.2 3.2h1.6v1.6H9.2zM5.2 7.2h1.6v1.6H5.2zM9.2 7.2h1.6v1.6H9.2zM5.2 11.2h1.6v1.6H5.2zM9.2 11.2h1.6v1.6H9.2z",
        ],
        IconName::Edit => &["M10.6 2.6l2.8 2.8L6 12.8l-3.4.6.6-3.4z", "M9.2 4l2.8 2.8"],
        IconName::Duplicate => &["M5.5 5.5h8v8h-8z", "M10.5 5.5V2.5h-8v8h3"],
        IconName::Trash => &["M2.8 4.2h10.4", "M6.2 4.2V2.6h3.6v1.6", "M4 4.2l.7 9.2h6.6l.7-9.2", "M6.7 6.6v4.6M9.3 6.6v4.6"],
        IconName::Eye => &[
            "M1.8 8c1.6-2.9 3.7-4.3 6.2-4.3s4.6 1.4 6.2 4.3c-1.6 2.9-3.7 4.3-6.2 4.3S3.4 10.9 1.8 8z",
            "M8 6.2a1.8 1.8 0 1 0 0 3.6a1.8 1.8 0 1 0 0-3.6z",
        ],
    }
}

#[component]
pub fn Icon(name: IconName) -> impl IntoView {
    let paths = shapes(name)
        .iter()
        .map(|&d: &&'static str| match d.strip_prefix("F:") {
            Some(filled) => view! { <path d=filled class="icon-fill"/> }.into_any(),
            None => view! { <path d=d/> }.into_any(),
        })
        .collect_view();
    view! {
        <svg class="icon" viewBox="0 0 16 16" aria-hidden="true" focusable="false">
            {paths}
        </svg>
    }
}
