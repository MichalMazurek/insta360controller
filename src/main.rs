mod audio;
mod background;
mod camera;
mod icons;
mod presets;
mod theme;
mod types;
mod ui;
mod vcam;
mod video;

use rune::AppSpec;
use types::SidebarTab;

fn main() {
    rune::run(AppSpec::<ui::AppState> {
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
    });
}
