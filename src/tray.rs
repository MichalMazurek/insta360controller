use crate::types::BackgroundEffect;
use crate::ui::AppState;
use rune::{AppHandle, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};
use std::sync::{Arc, Mutex};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TraySnapshot {
    pub visible: bool,
    pub connected: bool,
    pub vcam_active: bool,
    pub privacy_mode: bool,
    pub mic_muted: bool,
    pub gpu_available: bool,
    pub bg_effect: BackgroundEffect,
}

impl Default for TraySnapshot {
    fn default() -> Self {
        Self {
            visible: true,
            connected: false,
            vcam_active: false,
            privacy_mode: false,
            mic_muted: false,
            gpu_available: false,
            bg_effect: BackgroundEffect::None,
        }
    }
}

#[derive(Clone)]
pub struct TrayHandle {
    tray: Arc<Mutex<Option<Tray>>>,
    state: Arc<Mutex<TraySnapshot>>,
}

impl TrayHandle {
    /// Creates the native Linux StatusNotifierItem tray icon and `com.canonical.dbusmenu` menu.
    /// Returns `None` if the platform/session does not support a system tray.
    pub fn spawn(app: AppHandle<AppState>) -> Option<Self> {
        let state = Arc::new(Mutex::new(TraySnapshot::default()));
        let tray_slot: Arc<Mutex<Option<Tray>>> = Arc::new(Mutex::new(None));

        let initial_snap = state.lock().map(|s| s.clone()).unwrap_or_default();
        let spec = TraySpec::new(
            "dev.insta360controller",
            "Insta360 Link Controller",
            make_tray_icon(&initial_snap),
        )
        .tooltip(make_tooltip(&initial_snap))
        .menu(make_menu(&initial_snap));

        let cb_slot = tray_slot.clone();
        let cb_state = state.clone();
        let cb_app = app.clone();

        let tray = match Tray::new(spec, move |event| match event {
            TrayEvent::Activate { token } => {
                if cb_app.is_visible() {
                    cb_app.hide();
                    update_visible(&cb_state, &cb_slot, false);
                } else {
                    if let Some(tok) = token {
                        cb_app.activate(tok);
                    } else {
                        cb_app.open();
                    }
                    update_visible(&cb_state, &cb_slot, true);
                }
            }
            TrayEvent::MenuOpened => {
                let visible = cb_app.is_visible();
                if let Ok(mut st) = cb_state.lock() {
                    st.visible = visible;
                    let snap = st.clone();
                    drop(st);
                    if let Ok(guard) = cb_slot.lock() {
                        if let Some(ref t) = *guard {
                            t.set_menu(make_menu(&snap));
                        }
                    }
                }
            }
            TrayEvent::Menu(id) => match id.as_str() {
                "toggle-window" => {
                    if cb_app.is_visible() {
                        cb_app.hide();
                        update_visible(&cb_state, &cb_slot, false);
                    } else {
                        cb_app.open();
                        update_visible(&cb_state, &cb_slot, true);
                    }
                }
                "vcam" => {
                    cb_app.update(|s, _| s.toggle_vcam());
                }
                "privacy" => {
                    cb_app.update(|s, _| s.toggle_privacy());
                }
                "mic" => {
                    cb_app.update(|s, _| s.toggle_mic_mute());
                }
                "bg-none" => cb_app.update(|s, _| s.set_bg_effect(BackgroundEffect::None)),
                "bg-blur" => cb_app.update(|s, _| s.set_bg_effect(BackgroundEffect::SoftBlur)),
                "bg-bokeh" => cb_app.update(|s, _| s.set_bg_effect(BackgroundEffect::StrongBlur)),
                "bg-studio" => cb_app.update(|s, _| s.set_bg_effect(BackgroundEffect::StudioDark)),
                "bg-green" => cb_app.update(|s, _| s.set_bg_effect(BackgroundEffect::ChromaGreen)),
                "quit" => {
                    cb_app.quit();
                }
                _ => {}
            },
            _ => {}
        }) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("tray unavailable: {e}");
                return None;
            }
        };

        if let Ok(mut slot) = tray_slot.lock() {
            *slot = Some(tray);
        }

        Some(Self {
            tray: tray_slot,
            state,
        })
    }

    /// Updates tray icon color, tooltip, and menu checkmarks only when state actually changes.
    pub fn sync(&self, next: TraySnapshot) {
        let prev = match self.state.lock() {
            Ok(mut st) => {
                if *st == next {
                    return;
                }
                let old = st.clone();
                *st = next.clone();
                old
            }
            Err(_) => return,
        };

        if let Ok(guard) = self.tray.lock() {
            if let Some(ref t) = *guard {
                if prev.vcam_active != next.vcam_active || prev.privacy_mode != next.privacy_mode {
                    let _ = t.set_icon(make_tray_icon(&next));
                }
                t.set_tooltip(make_tooltip(&next));
                t.set_menu(make_menu(&next));
            }
        }
    }

    /// Explicitly drops the underlying tray icon on app exit.
    pub fn shutdown(&self) {
        if let Ok(mut slot) = self.tray.lock() {
            slot.take();
        }
    }
}

fn update_visible(
    state: &Arc<Mutex<TraySnapshot>>,
    slot: &Arc<Mutex<Option<Tray>>>,
    visible: bool,
) {
    let snap = if let Ok(mut st) = state.lock() {
        st.visible = visible;
        st.clone()
    } else {
        return;
    };
    if let Ok(guard) = slot.lock() {
        if let Some(ref t) = *guard {
            t.set_menu(make_menu(&snap));
        }
    }
}

fn make_tooltip(s: &TraySnapshot) -> String {
    let mut parts = vec!["Insta360 Link Controller"];
    if s.privacy_mode {
        parts.push("Privacy On");
    } else if s.vcam_active {
        parts.push("Virtual Cam Live");
    } else if s.connected {
        parts.push("Connected");
    }
    parts.join(" — ")
}

fn make_menu(s: &TraySnapshot) -> Vec<TrayItem> {
    let win_label = if s.visible {
        "Hide Controller"
    } else {
        "Show Controller"
    };
    let bg_item = |id: &str, label: &str, eff: BackgroundEffect| {
        TrayItem::check(id, label, s.bg_effect == eff).enabled(s.gpu_available)
    };
    vec![
        TrayItem::action("toggle-window", win_label),
        TrayItem::Separator,
        TrayItem::check("vcam", "Virtual Camera", s.vcam_active),
        TrayItem::check("privacy", "Privacy Mode", s.privacy_mode),
        TrayItem::check("mic", "Mute Microphone", s.mic_muted),
        TrayItem::submenu(
            "Background",
            [
                bg_item("bg-none", "None", BackgroundEffect::None),
                bg_item("bg-blur", "Blur", BackgroundEffect::SoftBlur),
                bg_item("bg-bokeh", "Bokeh", BackgroundEffect::StrongBlur),
                bg_item("bg-studio", "Studio", BackgroundEffect::StudioDark),
                bg_item("bg-green", "Green", BackgroundEffect::ChromaGreen),
            ],
        )
        .enabled(s.gpu_available),
        TrayItem::Separator,
        TrayItem::action("quit", "Quit"),
    ]
}

/// Renders a crisp 44×44 RGBA camera-lens tray glyph.
/// Color indicates live state: emerald when Virtual Cam is live, red when Privacy is on, light slate otherwise.
fn make_tray_icon(s: &TraySnapshot) -> TrayIcon {
    const SIZE: u32 = 44;
    let center = (SIZE as f32 - 1.0) * 0.5;
    let rgb = if s.privacy_mode {
        [239u8, 68, 68]
    } else if s.vcam_active {
        [22u8, 201, 129]
    } else {
        [232u8, 236, 240]
    };

    let mut pixels = vec![0u8; (SIZE * SIZE * 4) as usize];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let dx = x as f32 - center;
            let dy = y as f32 - center;
            let dist = (dx * dx + dy * dy).sqrt();
            // Outer lens ring
            let ring = (2.2 - (dist - 14.5).abs()).clamp(0.0, 1.0);
            // Inner aperture dot
            let dot = (6.2 - dist).clamp(0.0, 1.0);
            // Status badge slash when privacy is active
            let slash = if s.privacy_mode {
                let d_line = (dx + dy).abs() / std::f32::consts::SQRT_2;
                let in_circle = (19.0 - dist).clamp(0.0, 1.0);
                (2.4 - d_line).clamp(0.0, 1.0) * in_circle
            } else {
                0.0
            };
            let alpha = (ring.max(dot).max(slash) * 255.0).round() as u8;
            let idx = ((y * SIZE + x) * 4) as usize;
            pixels[idx..idx + 4].copy_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
        }
    }
    TrayIcon::rgba(SIZE, SIZE, pixels)
}
