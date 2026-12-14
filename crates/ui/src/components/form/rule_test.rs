//! The rule pages' test box: a URL, a file name and an optional size, and what the
//! rules as shown (with edits not yet confirmed by the engine) would do with such a
//! link. It runs the engine's own code (`ferrofetch_shared::view::rule_check`); nothing
//! typed here is saved.

use ferrofetch_shared::packaging::LocalDate;
use ferrofetch_shared::view::amounts::{parse_amount, AmountProblem, ByteUnit};
use ferrofetch_shared::view::rule_check::{check_filters, check_packagizer, Sample, SampleProblem};
use leptos::prelude::*;

use super::rule_editor::RuleKind;
use crate::components::tree_table::priority_label;
use crate::i18n::{self, t, Key};
use crate::state::stores;

/// JavaScript counts months from zero.
const FIRST_MONTH: u32 = 1;

/// Today in the user's time zone, as the engine dates a link added now.
fn today() -> LocalDate {
    let now = js_sys::Date::new_0();
    LocalDate {
        year: now.get_full_year() as i32,
        month: now.get_month() + FIRST_MONTH,
        day: now.get_date(),
    }
}

fn yes_no(on: bool) -> Key {
    if on {
        Key::ExtractYes
    } else {
        Key::ExtractNo
    }
}

#[component]
pub fn RuleTest(kind: RuleKind) -> impl IntoView {
    let settings = stores().settings;
    let url = RwSignal::new(String::new());
    let file_name = RwSignal::new(String::new());
    let size = RwSignal::new(String::new());
    let unit = RwSignal::new(ByteUnit::Mega);
    let prefix = match kind {
        RuleKind::Packagizer => "pk-test",
        RuleKind::Filter => "ft-test",
    };
    let (url_id, name_id, size_id) = (
        format!("{prefix}-url"),
        format!("{prefix}-name"),
        format!("{prefix}-size"),
    );

    // `None` while the box is empty; `Err` with the reason it cannot run.
    let sample = Memo::new(move |_| {
        let (u, n, sz) = (url.get(), file_name.get(), size.get());
        if u.trim().is_empty() && n.trim().is_empty() {
            return None;
        }
        let size = if sz.trim().is_empty() {
            None
        } else {
            match parse_amount(&sz, unit.get(), i18n::language()) {
                Ok(bytes) => Some(bytes),
                Err(AmountProblem::DecimalSeparator) => {
                    return Some(Err(Key::ProblemDecimalSeparator))
                }
                Err(AmountProblem::NotANumber) => return Some(Err(Key::ProblemNotNumber)),
            }
        };
        Some(Ok(Sample {
            url: u,
            file_name: n,
            size,
        }))
    });
    let sample_problem = |problem: SampleProblem| match problem {
        SampleProblem::BadUrl => Key::TestBadUrl,
        SampleProblem::NoFileName => Key::TestNoFileName,
    };
    let names = move |indexes: &[usize]| -> Vec<String> {
        settings.current.with(|s| match kind {
            RuleKind::Packagizer => indexes
                .iter()
                .filter_map(|i| s.packagizer.get(*i).map(|r| r.name.clone()))
                .collect(),
            RuleKind::Filter => indexes
                .iter()
                .filter_map(|i| s.filters.get(*i).map(|r| r.name.clone()))
                .collect(),
        })
    };
    let matched_view = move |matched: Vec<usize>| {
        let names = names(&matched);
        if names.is_empty() {
            return view! { <p class="test-line">{move || t(Key::TestNoRuleMatches)}</p> }
                .into_any();
        }
        view! {
            <div class="test-line">
                <span class="test-label">{move || t(Key::TestMatchingRules)}</span>
                <ol class="test-rules">
                    {names.into_iter().map(|name| view! { <li>{name}</li> }).collect_view()}
                </ol>
            </div>
        }
        .into_any()
    };

    let result = move || {
        let sample = match sample.get() {
            None => {
                return view! { <p class="field-hint">{move || t(Key::TestEmpty)}</p> }.into_any()
            }
            Some(Err(key)) => {
                return view! { <p class="field-error" role="alert">{move || t(key)}</p> }
                    .into_any()
            }
            Some(Ok(sample)) => sample,
        };
        match kind {
            RuleKind::Packagizer => {
                let outcome = settings
                    .current
                    .with(|s| check_packagizer(s, &sample, today()));
                match outcome {
                    Err(problem) => {
                        let key = sample_problem(problem);
                        view! { <p class="field-error" role="alert">{move || t(key)}</p> }
                            .into_any()
                    }
                    Ok(outcome) => {
                        let p = outcome.placement;
                        let rows = vec![
                            (Key::PropSaveTo, p.save_to.clone()),
                            (Key::AddLinksPackageName, p.package_name.clone()),
                        ];
                        let flags = vec![
                            (Key::PropPriority, priority_label(p.link_priority)),
                            (Key::AddLinksExtract, yes_no(p.auto_extract)),
                            (Key::AddLinksAutoStart, yes_no(p.auto_start)),
                            (Key::RuleSetEnabled, yes_no(p.enabled)),
                        ];
                        view! {
                            {matched_view(outcome.matched)}
                            <dl class="test-result">
                                {rows
                                    .into_iter()
                                    .map(|(label, value)| {
                                        view! {
                                            <dt>{move || t(label)}</dt>
                                            <dd class="test-value">{value}</dd>
                                        }
                                    })
                                    .collect_view()}
                                {flags
                                    .into_iter()
                                    .map(|(label, value)| {
                                        view! {
                                            <dt>{move || t(label)}</dt>
                                            <dd>{move || t(value)}</dd>
                                        }
                                    })
                                    .collect_view()}
                            </dl>
                        }
                        .into_any()
                    }
                }
            }
            RuleKind::Filter => {
                let outcome = settings
                    .current
                    .with(|s| check_filters(&s.filters, &sample));
                match outcome {
                    Err(problem) => {
                        let key = sample_problem(problem);
                        view! { <p class="field-error" role="alert">{move || t(key)}</p> }
                            .into_any()
                    }
                    Ok(outcome) => {
                        let verdict = match outcome.dropped_by.map(|i| names(&[i])) {
                            Some(name) => view! {
                                <p class="test-verdict is-dropped">
                                    {move || t(Key::TestDroppedBy)} " " <strong>{name.join("")}</strong>
                                </p>
                            }
                            .into_any(),
                            None => view! {
                                <p class="test-verdict is-kept">{move || t(Key::TestKept)}</p>
                            }
                            .into_any(),
                        };
                        view! { {verdict} {matched_view(outcome.matched)} }.into_any()
                    }
                }
            }
        }
    };

    view! {
        <section class="settings-group rule-test" aria-labelledby=format!("{prefix}-title")>
            <h3 class="group-title" id=format!("{prefix}-title")>{move || t(Key::TestTitle)}</h3>
            <div class="setting-row">
                <label class="setting-label" for=url_id.clone()>{move || t(Key::PropUrl)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id=url_id
                            class="text-input input-wide"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            placeholder=move || t(Key::TestUrlExample)
                            prop:value=move || url.get()
                            on:input=move |event| url.set(event_target_value(&event))
                        />
                    </div>
                </div>
            </div>
            <div class="setting-row">
                <label class="setting-label" for=name_id.clone()>{move || t(Key::RuleFileName)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id=name_id
                            class="text-input input-wide"
                            type="text"
                            spellcheck="false"
                            autocomplete="off"
                            placeholder=move || t(Key::TestNameExample)
                            prop:value=move || file_name.get()
                            on:input=move |event| file_name.set(event_target_value(&event))
                        />
                    </div>
                </div>
            </div>
            <div class="setting-row">
                <label class="setting-label" for=size_id.clone()>{move || t(Key::ColSize)}</label>
                <div class="setting-control">
                    <div class="setting-line">
                        <input
                            id=size_id
                            class="text-input input-number"
                            type="text"
                            inputmode="decimal"
                            autocomplete="off"
                            placeholder=move || t(Key::TestSizeUnknown)
                            prop:value=move || size.get()
                            on:input=move |event| size.set(event_target_value(&event))
                        />
                        <select
                            class="select"
                            aria-label=move || t(Key::Unit)
                            on:change=move |event| {
                                let chosen = event_target_value(&event).parse::<usize>().ok();
                                if let Some(u) = chosen.and_then(|i| ByteUnit::ALL.get(i)) {
                                    unit.set(*u);
                                }
                            }
                        >
                            {ByteUnit::ALL
                                .into_iter()
                                .enumerate()
                                .map(|(index, u)| {
                                    view! {
                                        <option value=index.to_string() prop:selected=move || unit.get() == u>
                                            {u.symbol()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    </div>
                </div>
            </div>
            <div class="test-output" aria-live="polite">{result}</div>
        </section>
    }
}
