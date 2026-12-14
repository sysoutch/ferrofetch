//! Ferrofetch's front end: a Leptos client-side app hosted in the desktop shell's web
//! view. A development or demo build also runs in any browser on built-in demo data
//! (`trunk serve`); the page built for the app (`trunk build --release`) has no demo data.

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
