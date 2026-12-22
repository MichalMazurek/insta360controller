use serde::{Deserialize, Serialize};

pub const INSTA360_VID: u16 = 0x2e1a;

pub const XU1_GUID_BYTES: [u8; 16] = [
    0x2d, 0x67, 0xf1, 0xfa, 0x1b, 0xb7, 0x93, 0x47, 0x8c, 0x91, 0x7b, 0x1c, 0x9b, 0x7f, 0x95, 0xf8,
];
pub const XU2_GUID_BYTES: [u8; 16] = [
    0x49, 0xe6, 0x07, 0xe3, 0x18, 0x46, 0xff, 0xa3, 0x82, 0xfc, 0x2d, 0x8b, 0x5f, 0x21, 0x67, 0x73,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UvcUnitIds {
    pub control_interface: u8,
    pub input_terminal_id: u8,
    pub processing_unit_id: u8,
    pub extension_unit_id: u8,
    pub extension_unit2_id: u8,
}

impl Default for UvcUnitIds {
    fn default() -> Self {
        Self {
            control_interface: 0,
            input_terminal_id: 1,
            processing_unit_id: 2,
            extension_unit_id: 9,
            extension_unit2_id: 10,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum VideoMode {
    #[default]
    Normal = 0,
    AutoTracking = 1,
    WhiteBoard = 4,
    OverheadShot = 5,
    DeskView = 6,
    AutoFraming = 7,
    SmartWhiteBoard = 8,
}

impl VideoMode {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::AutoTracking,
            4 => Self::WhiteBoard,
            5 => Self::OverheadShot,
            6 => Self::DeskView,
            7 => Self::AutoFraming,
            8 | 10 => Self::SmartWhiteBoard,
            _ => Self::Normal,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Normal => "Normal",
            Self::AutoTracking => "AI Tracking",
            Self::WhiteBoard => "Whiteboard",
            Self::OverheadShot => "Overhead",
            Self::DeskView => "DeskView",
            Self::AutoFraming => "Auto Framing",
            Self::SmartWhiteBoard => "Smart WB",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum CompositionStyle {
    Custom = 0,
    #[default]
    Head = 1,
    HalfBody = 2,
    WholeBody = 3,
}

impl CompositionStyle {
    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Head,
            2 => Self::HalfBody,
            3 => Self::WholeBody,
            _ => Self::Head,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Custom => "Custom",
            Self::Head => "Head",
            Self::HalfBody => "Half Body",
            Self::WholeBody => "Full Body",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum TrackSpeed {
    Fast = 0,
    #[default]
    Normal = 1,
    Slow = 2,
}

impl TrackSpeed {
    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Fast,
            1 => Self::Normal,
            _ => Self::Slow,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fast => "Fast",
            Self::Normal => "Normal",
            Self::Slow => "Slow",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum AudioCaptureMode {
    #[default]
    VoiceFocus = 1,
    VoiceSuppression = 2,
    MusicBalance = 3,
    Original = 4,
}

impl AudioCaptureMode {
    pub const ALL: [Self; 4] = [
        Self::VoiceFocus,
        Self::VoiceSuppression,
        Self::MusicBalance,
        Self::Original,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            2 => Self::VoiceSuppression,
            3 => Self::MusicBalance,
            4 => Self::Original,
            _ => Self::VoiceFocus,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::VoiceFocus => "Voice Focus",
            Self::VoiceSuppression => "Noise Supp.",
            Self::MusicBalance => "Music",
            Self::Original => "Original",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum FilterMode {
    #[default]
    None = 0,
    Style1 = 1,
    Style2 = 2,
    Fresh = 3,
    Amber = 4,
    Film1 = 5,
    Film2 = 6,
    Cool = 7,
    Warm = 8,
}

impl FilterMode {
    pub const ALL: [Self; 9] = [
        Self::None,
        Self::Style1,
        Self::Style2,
        Self::Fresh,
        Self::Amber,
        Self::Film1,
        Self::Film2,
        Self::Cool,
        Self::Warm,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Style1,
            2 => Self::Style2,
            3 => Self::Fresh,
            4 => Self::Amber,
            5 => Self::Film1,
            6 => Self::Film2,
            7 => Self::Cool,
            8 => Self::Warm,
            _ => Self::None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Style1 => "Portrait",
            Self::Style2 => "Daylight",
            Self::Fresh => "Fresh",
            Self::Amber => "Amber",
            Self::Film1 => "Film 1",
            Self::Film2 => "Film 2",
            Self::Cool => "Cool",
            Self::Warm => "Warm",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[repr(u8)]
pub enum PowerLineFrequency {
    Disabled = 0,
    #[default]
    Hz50 = 1,
    Hz60 = 2,
}

impl PowerLineFrequency {
    pub fn from_i32(v: i32) -> Self {
        match v {
            0 => Self::Disabled,
            2 => Self::Hz60,
            _ => Self::Hz50,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Disabled => "Off",
            Self::Hz50 => "50 Hz",
            Self::Hz60 => "60 Hz",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExtendFunction {
    AiZoom = 0,
    Hdr = 2,
    HorizontalMirror = 3,
    AllGestures = 4,
    VerticalMirror = 12,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum BackgroundEffect {
    #[default]
    None,
    SoftBlur,
    StrongBlur,
    StudioDark,
    ChromaGreen,
    CustomImage,
}

impl BackgroundEffect {
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::SoftBlur => "Blur",
            Self::StrongBlur => "Bokeh",
            Self::StudioDark => "Studio",
            Self::ChromaGreen => "Green",
            Self::CustomImage => "Image",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarTab {
    #[default]
    View,
    Effects,
    More,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureFormat {
    pub width: u32,
    pub height: u32,
    pub fps_options: Vec<u32>,
}

impl CaptureFormat {
    pub fn short_label(&self) -> String {
        match (self.width, self.height) {
            (3840, 2160) => "4K".to_string(),
            (1920, 1080) => "1080p".to_string(),
            (1920, 1440) => "1440p 4:3".to_string(),
            (1280, 720) => "720p".to_string(),
            (1280, 960) => "960p 4:3".to_string(),
            (w, h) => format!("{w}×{h}"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CtrlRange {
    pub min: i32,
    pub max: i32,
    pub step: i32,
    pub default: i32,
}

impl Default for CtrlRange {
    fn default() -> Self {
        Self { min: 0, max: 100, step: 1, default: 50 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub id: u64,
    pub name: String,
    pub pan: i32,
    pub tilt: i32,
    pub zoom: i32,
    pub video_mode: VideoMode,
    pub auto_focus: bool,
    pub focus: i32,
    pub auto_wb: bool,
    pub wb_temp: i32,
}

#[derive(Debug, Clone)]
pub struct XuScanEntry {
    pub unit: u8,
    pub selector: u8,
    pub len: u16,
    pub info: Option<u8>,
    pub hex_preview: String,
    pub ascii_preview: String,
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub timestamp: String,
    pub target: String,
    pub message: String,
    pub is_error: bool,
}

#[derive(Debug, Clone)]
pub struct CameraInfo {
    pub video_path: String,
    pub vendor_id: u16,
    pub product_id: u16,
    pub product_name: String,
    pub firmware: String,
    pub serial: String,
    pub unit_ids: UvcUnitIds,
    pub formats: Vec<CaptureFormat>,
}

#[derive(Debug, Clone)]
pub struct CameraSnapshot {
    pub connected: bool,
    pub info: Option<CameraInfo>,
    pub pan: i32,
    pub tilt: i32,
    pub zoom: i32,
    pub pan_range: CtrlRange,
    pub tilt_range: CtrlRange,
    pub zoom_range: CtrlRange,
    pub auto_focus: bool,
    pub focus: i32,
    pub focus_range: CtrlRange,
    pub auto_wb: bool,
    pub wb_temp: i32,
    pub wb_range: CtrlRange,
    pub brightness: i32,
    pub contrast: i32,
    pub saturation: i32,
    pub hue: i32,
    pub sharpness: i32,
    pub power_line: PowerLineFrequency,
    pub ev_comp: f32,
    pub video_mode: VideoMode,
    pub deskview_tilt_deg: i32,
    pub composition_style: CompositionStyle,
    pub track_speed: TrackSpeed,
    pub extend_bits: u16,
    pub audio_nr: bool,
    pub audio_mode: AudioCaptureMode,
    pub filter_mode: FilterMode,
    pub privacy_mode: bool,
    pub mic_source: Option<String>,
    pub mic_muted: bool,
    pub mic_volume_pct: u32,
}

impl Default for CameraSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            info: None,
            pan: 0,
            tilt: 0,
            zoom: 100,
            pan_range: CtrlRange { min: -522000, max: 522000, step: 3600, default: 0 },
            tilt_range: CtrlRange { min: -324000, max: 360000, step: 3600, default: 0 },
            zoom_range: CtrlRange { min: 100, max: 400, step: 1, default: 100 },
            auto_focus: true,
            focus: 50,
            focus_range: CtrlRange { min: 0, max: 100, step: 1, default: 50 },
            auto_wb: true,
            wb_temp: 5500,
            wb_range: CtrlRange { min: 2000, max: 10000, step: 1, default: 6400 },
            brightness: 50,
            contrast: 50,
            saturation: 50,
            hue: 0,
            sharpness: 50,
            power_line: PowerLineFrequency::Hz50,
            ev_comp: 0.0,
            video_mode: VideoMode::Normal,
            deskview_tilt_deg: -45,
            composition_style: CompositionStyle::Head,
            track_speed: TrackSpeed::Normal,
            extend_bits: 0,
            audio_nr: true,
            audio_mode: AudioCaptureMode::VoiceFocus,
            filter_mode: FilterMode::None,
            privacy_mode: false,
            mic_source: None,
            mic_muted: false,
            mic_volume_pct: 100,
        }
    }
}

impl CameraSnapshot {
    pub fn ext_enabled(&self, func: ExtendFunction) -> bool {
        (self.extend_bits & (1u16 << (func as u8))) != 0
    }
}

pub enum WorkerCommand {
    Refresh,
    StepPanTilt { d_pan: i32, d_tilt: i32 },
    ResetGimbal,
    SetZoom(i32),
    SetAutoFocus(bool),
    SetFocus(i32),
    SetAutoWb(bool),
    SetWbTemp(i32),
    SetBrightness(i32),
    SetContrast(i32),
    SetSaturation(i32),
    SetHue(i32),
    SetSharpness(i32),
    SetPowerLine(PowerLineFrequency),
    SetEvComp(f32),
    SetVideoMode(VideoMode),
    SetDeskViewTilt(i32),
    SetCompositionStyle(CompositionStyle),
    SetTrackSpeed(TrackSpeed),
    SetExtendFunc { func: ExtendFunction, enable: bool },
    SetAudioNr(bool),
    SetAudioMode(AudioCaptureMode),
    SetFilter(FilterMode),
    SetPrivacy(bool),
    SetMicMute(bool),
    SetMicVolume(u32),
    ApplyPreset(Preset),
    ScanXu { unit: u8 },
}

pub enum WorkerEvent {
    State(CameraSnapshot),
    XuScan { unit: u8, entries: Vec<XuScanEntry> },
    Log(LogEntry),
}
