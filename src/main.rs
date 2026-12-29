//! Notefy — a minimal Obsidian-inspired Markdown notes app (egui/eframe).
//! See AGENTS.md for the module map.

// no console window next to the app
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod browser;
mod cloud;
mod code;
mod companion;
mod config;
mod export;
mod gestures;
mod keybinds;
mod live;
mod math;
mod math_ref;
mod pdf;
mod references;
mod semantic;
mod tasks;
mod theme;
mod update;
mod vault;

use app::Notefy;
use config::load_vault_config;
use eframe::egui;
use std::path::PathBuf;
pub(crate) use theme::icon;

fn main() -> eframe::Result {
    let vault = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .or_else(load_vault_config)
        .unwrap_or_else(|| config::home().join("Notefy"));
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/logo.png"))
        .expect("bundled logo is a valid PNG");
    #[cfg_attr(not(windows), allow(unused_mut))]
    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1100.0, 720.0])
            .with_min_inner_size([400.0, 400.0])
            .with_title("Notefy")
            .with_icon(icon),
        ..Default::default()
    };
    // Windows: Intel's Vulkan driver crashes before the first frame, so use DX12 unless
    // WGPU_BACKEND says otherwise.
    #[cfg(windows)]
    if std::env::var_os("WGPU_BACKEND").is_none() {
        let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        setup.instance_descriptor.backends = eframe::wgpu::Backends::DX12;
        options.wgpu_options.wgpu_setup = setup.into();
    }
    eframe::run_native(
        "Notefy",
        options,
        Box::new(|cc| Ok(Box::new(Notefy::new(cc, vault)))),
    )
}
