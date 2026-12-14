//! Ferrofetch's front end: a Leptos client-side app hosted in the desktop shell's web
//! view (or, with the in-browser mock, in any browser via `trunk serve`).

mod app;
mod backend;
mod components;
mod i18n;
mod state;
mod views;

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(app::App);
}
