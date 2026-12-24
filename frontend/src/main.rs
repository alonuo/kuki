mod api;
mod mount_page;
mod strm_page;
mod pay_page;
mod db_page;
mod player_page;
mod settings_page;
mod archive_page;
mod pages;
mod types;
mod ui;
use leptos::*;

use crate::ui::App;

fn main() {
    console_error_panic_hook::set_once();
    mount_to_body(|| view! { <App/> });
}
