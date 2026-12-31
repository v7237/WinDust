#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(any(feature = "glow", feature = "wgpu")))]
compile_error!("windust-gui requires either the 'glow' (default) or 'wgpu' feature to be enabled.");

mod app;
mod present;
mod state;
mod theme;
mod views;
mod worker;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use windust_catalog::{Catalog, CatalogSyncConfig};
use windust_core::WinDustPaths;
use windust_winops::RealSystemBackend;

use crate::app::WinDustGuiApp;
use crate::worker::RepaintNotifier;

/// Default initial window size (`1080x700`) with executive breathing room, scaling cleanly down to `760x500`.
pub const INITIAL_WINDOW_SIZE: [f32; 2] = [1080.0, 700.0];

/// Minimum allowed window size (`760x500`) preventing cramped layouts.
pub const MIN_WINDOW_SIZE: [f32; 2] = [760.0, 500.0];

/// Embedded 64x64 RGBA window icon generated from `assets/windust-logo.svg`.
pub const WINDOW_ICON_SIZE: u32 = 64;
const WINDOW_ICON_RGBA: &[u8] = include_bytes!("../../../assets/windust-icon-64.rgba");

/// Loads the embedded WinDust window icon for `eframe::NativeOptions` without runtime decoding.
#[must_use]
pub(crate) fn load_window_icon() -> Arc<egui::IconData> {
    Arc::new(egui::IconData {
        rgba: WINDOW_ICON_RGBA.to_vec(),
        width: WINDOW_ICON_SIZE,
        height: WINDOW_ICON_SIZE,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RendererChoice {
    #[cfg(feature = "glow")]
    Glow,
    #[cfg(feature = "wgpu")]
    Wgpu,
}

impl RendererChoice {
    #[must_use]
    const fn label(self) -> &'static str {
        match self {
            #[cfg(feature = "glow")]
            Self::Glow => "glow",
            #[cfg(feature = "wgpu")]
            Self::Wgpu => "wgpu",
        }
    }
}

fn select_renderer_from_args() -> RendererChoice {
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--renderer"
            && let Some(val) = args.next()
        {
            #[cfg(feature = "wgpu")]
            if val.eq_ignore_ascii_case("wgpu") {
                return RendererChoice::Wgpu;
            }
            #[cfg(feature = "glow")]
            if val.eq_ignore_ascii_case("glow") {
                return RendererChoice::Glow;
            }
        }
    }

    #[cfg(all(feature = "wgpu", not(feature = "glow")))]
    {
        RendererChoice::Wgpu
    }
    #[cfg(feature = "glow")]
    {
        RendererChoice::Glow
    }
}

fn build_native_options(choice: RendererChoice) -> eframe::NativeOptions {
    let viewport = egui::ViewportBuilder::default()
        .with_title("WinDust")
        .with_icon(load_window_icon())
        .with_inner_size(INITIAL_WINDOW_SIZE)
        .with_min_inner_size(MIN_WINDOW_SIZE);

    let mut options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    match choice {
        #[cfg(feature = "glow")]
        RendererChoice::Glow => {
            options.renderer = eframe::Renderer::Glow;
        }
        #[cfg(feature = "wgpu")]
        RendererChoice::Wgpu => {
            options.renderer = eframe::Renderer::Wgpu;
            #[cfg(windows)]
            {
                // Explicitly restrict to PRIMARY backends (DX12/Vulkan) on Windows to avoid
                // WGL OpenGL probe crashes on x86_64-pc-windows-gnu and support DX12/WARP.
                options.wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(
                    eframe::egui_wgpu::WgpuSetupCreateNew {
                        instance_descriptor: wgpu::InstanceDescriptor {
                            backends: wgpu::Backends::PRIMARY,
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                );
            }
        }
    }

    options
}

fn main() -> eframe::Result {
    let paths = WinDustPaths::resolve().expect("failed to resolve WinDust runtime directories");
    let loaded = Catalog::load_best(&paths.cache, &CatalogSyncConfig::default());
    let catalog = Arc::new(loaded.catalog);
    let catalog_trust = loaded.trust;
    let backend = Arc::new(
        RealSystemBackend::new().expect("failed to initialize WinDust Windows system backend"),
    );

    let choice = select_renderer_from_args();
    let renderer_label = choice.label();
    let native_options = build_native_options(choice);

    eframe::run_native(
        "WinDust",
        native_options,
        Box::new(move |cc| {
            theme::apply_dark_theme(&cc.egui_ctx);
            let ctx_for_worker = cc.egui_ctx.clone();
            let notifier: RepaintNotifier = Arc::new(move || {
                ctx_for_worker.request_repaint();
            });
            Ok(Box::new(WinDustGuiApp::new(
                backend,
                catalog,
                catalog_trust,
                paths,
                renderer_label,
                notifier,
            )))
        }),
    )
}
