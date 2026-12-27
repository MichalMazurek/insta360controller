mod audio;
mod background;
mod camera;
mod icons;
mod presets;
mod theme;
mod tray;
mod types;
mod ui;
mod vcam;
mod video;

use rune::{App, AppSpec};
use types::SidebarTab;

fn main() {
    let is_headless = std::env::args().any(|a| {
        matches!(
            a.as_str(),
            "--snap" | "--frames" | "--tree" | "--strip" | "--trace" | "--video" | "--help"
        )
    });

    let spec = AppSpec::<ui::AppState> {
        setup: Some(ui::setup),
        poll: Some(ui::poll),
        scenes: &[
            ("view-popup", |s| {
                s.setup_demo_scene(SidebarTab::View, true);
            }),
            ("effects", |s| {
                s.setup_demo_scene(SidebarTab::Effects, false);
                s.cam.auto_focus = false;
                s.cam.focus = 64;
                s.cam.auto_wb = false;
                s.cam.wb_temp = 5200;
            }),
            ("debug", |s| {
                s.setup_demo_scene(SidebarTab::More, false);
            }),
        ],
        ..AppSpec::new("Insta360 Link Controller", (1280.0, 760.0), ui::AppState::new, ui::view)
    };

    let app = App::new(spec).keep_running().on_close(|s, _| {
        // Closing the window hides it to the tray while camera & virtual camera keep running.
        s.sync_tray(false);
    });
    let app_handle = app.handle();
    let tray_handle = if is_headless {
        None
    } else {
        tray::TrayHandle::spawn(app_handle.clone())
    };
    let tray_for_state = tray_handle.clone();
    let handle_for_state = app_handle.clone();
    if !is_headless {
        app_handle.update(move |s, _| {
            s.app_handle = Some(handle_for_state);
            s.tray = tray_for_state;
        });
    }

    app.run();

    if let Some(t) = tray_handle {
        t.shutdown();
    }
}
