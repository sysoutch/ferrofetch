//! Total speed over the last `GRAPH_SECONDS`, one thin bar per second like iron
//! filings standing in a field; the newest second in the accent colour. Drawn on a
//! canvas in at most one animation frame per change (a progress tick, the idle sample,
//! a theme or size change), none while the window is hidden, and once when it shows
//! again.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use ferrofetch_shared::view::frame_gate::FrameGate;

use leptos::html;
use leptos::prelude::*;
use send_wrapper::SendWrapper;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use web_sys::{CanvasRenderingContext2d, HtmlCanvasElement};

use crate::i18n::{t, Key};
use crate::state::stores;
use crate::state::totals::{now_ms, Sample, GRAPH_SECONDS};

const MS_PER_SEC: f64 = 1000.0;
/// Share of each second's slot the bar fills; the gap is what makes them read as filings.
const BAR_FILL: f64 = 0.45;
/// The scale never drops below this, so a trickle does not fill the graph.
const MIN_SCALE_BPS: f64 = 64.0 * 1024.0;
/// Headroom above the highest bar, as a share of the height.
const TOP_GAP: f64 = 0.12;
/// Height of the baseline and of a bar for a second with no speed, in CSS pixels.
const BASELINE: f64 = 1.0;
/// Colours come from these custom properties, so the graph follows the theme.
const VAR_BAR: &str = "--graph-bar";
const VAR_BAR_NOW: &str = "--graph-bar-now";
const VAR_BASELINE: &str = "--graph-baseline";

#[component]
pub fn SpeedGraph() -> impl IntoView {
    let canvas = NodeRef::<html::Canvas>::new();
    let history = stores().totals.history;
    let settings = stores().settings.current;
    let gate = Rc::new(RefCell::new(FrameGate::new()));

    // One way in for every reason to redraw: at most one frame pending, none while
    // hidden (`FrameGate`). The frame comes after the theme attribute is applied.
    let schedule = {
        let gate = Rc::clone(&gate);
        move || {
            if !gate.borrow_mut().want_frame(document_hidden()) {
                return;
            }
            let gate = Rc::clone(&gate);
            request_animation_frame(move || {
                gate.borrow_mut().frame_ran();
                if let Some(element) = canvas.get_untracked() {
                    redraw(&element, history);
                }
            });
        }
    };

    // A new sample, or a theme or density change (other colours, another size).
    let on_change = schedule.clone();
    Effect::new(move |_| {
        history.track();
        settings.with(|s| (s.appearance.theme, s.appearance.density));
        if canvas.get().is_some() {
            on_change();
        }
    });

    // Back from hidden: one redraw for everything skipped.
    let on_visible = schedule.clone();
    let visibility = Closure::<dyn Fn()>::new(on_visible);
    let document = web_sys::window().and_then(|w| w.document());
    if let Some(document) = &document {
        let _ = document.add_event_listener_with_callback(
            "visibilitychange",
            visibility.as_ref().unchecked_ref(),
        );
    }

    // The canvas changed size (density, system theme, zoom): redraw sharp at the new size.
    let on_resize = schedule;
    let resized = Closure::<dyn Fn()>::new(on_resize);
    let observer = web_sys::ResizeObserver::new(resized.as_ref().unchecked_ref()).ok();
    if let Some(observer) = observer.clone() {
        Effect::new(move |_| {
            if let Some(element) = canvas.get() {
                observer.observe(&element);
            }
        });
    }

    // Page objects are not `Send`; the page is single-threaded, so the wrapper only
    // satisfies the cleanup's signature.
    let held = SendWrapper::new((document, visibility, observer, resized));
    on_cleanup(move || {
        let (document, visibility, observer, _resized) = held.take();
        if let Some(document) = document {
            let _ = document.remove_event_listener_with_callback(
                "visibilitychange",
                visibility.as_ref().unchecked_ref(),
            );
        }
        if let Some(observer) = observer {
            observer.disconnect();
        }
    });

    view! {
        <canvas
            node_ref=canvas
            class="speed-graph"
            role="img"
            aria-label=move || t(Key::SpeedGraphLabel)
        ></canvas>
    }
}

fn document_hidden() -> bool {
    web_sys::window()
        .and_then(|w| w.document())
        .is_none_or(|d| d.hidden())
}

fn redraw(canvas: &HtmlCanvasElement, history: RwSignal<VecDeque<Sample>>) {
    if document_hidden() {
        return;
    }
    let buckets = history.with_untracked(|h| per_second(h.iter(), now_ms()));
    draw(canvas, &buckets);
}

/// Mean speed of each of the last `GRAPH_SECONDS` seconds, oldest first; zero for a
/// second without samples.
fn per_second<'a>(samples: impl Iterator<Item = &'a Sample>, now: f64) -> Vec<f64> {
    let mut sums = vec![0.0; GRAPH_SECONDS];
    let mut counts = vec![0u32; GRAPH_SECONDS];
    for sample in samples {
        let age = (now - sample.at_ms) / MS_PER_SEC;
        if !(0.0..GRAPH_SECONDS as f64).contains(&age) {
            continue;
        }
        let slot = GRAPH_SECONDS - 1 - age as usize;
        sums[slot] += sample.speed_bps as f64;
        counts[slot] += 1;
    }
    sums.iter()
        .zip(counts)
        .map(|(sum, count)| if count == 0 { 0.0 } else { sum / count as f64 })
        .collect()
}

fn draw(canvas: &HtmlCanvasElement, buckets: &[f64]) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let ratio = window.device_pixel_ratio();
    let css_width = canvas.client_width() as f64;
    let css_height = canvas.client_height() as f64;
    if css_width <= 0.0 || css_height <= 0.0 {
        return;
    }
    let pixel_width = (css_width * ratio).round() as u32;
    let pixel_height = (css_height * ratio).round() as u32;
    if canvas.width() != pixel_width || canvas.height() != pixel_height {
        canvas.set_width(pixel_width);
        canvas.set_height(pixel_height);
    }
    let Some(ctx) = canvas
        .get_context("2d")
        .ok()
        .flatten()
        .and_then(|c| c.dyn_into::<CanvasRenderingContext2d>().ok())
    else {
        return;
    };
    let Some(style) = window.get_computed_style(canvas).ok().flatten() else {
        return;
    };
    let colour = |name: &str| style.get_property_value(name).unwrap_or_default();

    // Work in CSS pixels; the transform maps them onto the sharper device pixels.
    let _ = ctx.set_transform(ratio, 0.0, 0.0, ratio, 0.0, 0.0);
    ctx.clear_rect(0.0, 0.0, css_width, css_height);

    ctx.set_fill_style_str(&colour(VAR_BASELINE));
    ctx.fill_rect(0.0, css_height - BASELINE, css_width, BASELINE);

    let peak = buckets.iter().copied().fold(MIN_SCALE_BPS, f64::max);
    let usable = css_height * (1.0 - TOP_GAP);
    let slot = css_width / buckets.len() as f64;
    let bar_width = (slot * BAR_FILL).max(BASELINE);
    let bar_colour = colour(VAR_BAR);
    let now_colour = colour(VAR_BAR_NOW);
    let last = buckets.len().saturating_sub(1);
    for (i, value) in buckets.iter().enumerate() {
        if *value <= 0.0 {
            continue;
        }
        let height = (value / peak * usable).max(BASELINE);
        ctx.set_fill_style_str(if i == last { &now_colour } else { &bar_colour });
        let x = i as f64 * slot + (slot - bar_width) / 2.0;
        ctx.fill_rect(x, css_height - height, bar_width, height);
    }
}
