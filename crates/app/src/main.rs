// A release build is a window program: no console window behind it.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    ferrofetch_app_lib::run();
}
