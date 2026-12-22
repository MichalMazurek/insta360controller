use std::process::Command;

#[derive(Debug, Clone, Default)]
pub struct MicStatus {
    pub source_name: Option<String>,
    pub muted: bool,
    pub volume_pct: u32,
}

pub fn find_insta360_source() -> Option<String> {
    let out = Command::new("pactl").args(["list", "sources", "short"]).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    for line in text.lines() {
        let mut cols = line.split_whitespace();
        let _id = cols.next()?;
        let name = cols.next()?;
        let lower = name.to_ascii_lowercase();
        if lower.contains("insta360") {
            return Some(name.to_string());
        }
    }
    None
}

pub fn query_mic_status() -> MicStatus {
    let Some(source) = find_insta360_source() else {
        return MicStatus::default();
    };
    let muted = Command::new("pactl")
        .args(["get-source-mute", &source])
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("yes"))
        .unwrap_or(false);

    let volume_pct = Command::new("pactl")
        .args(["get-source-volume", &source])
        .output()
        .ok()
        .and_then(|o| {
            let s = String::from_utf8_lossy(&o.stdout);
            s.split_whitespace()
                .find_map(|tok| tok.strip_suffix('%').and_then(|n| n.parse::<u32>().ok()))
        })
        .unwrap_or(100);

    MicStatus {
        source_name: Some(source),
        muted,
        volume_pct,
    }
}

pub fn set_mic_mute(source: &str, muted: bool) -> Result<(), String> {
    let arg = if muted { "1" } else { "0" };
    let status = Command::new("pactl")
        .args(["set-source-mute", source, arg])
        .status()
        .map_err(|e| format!("pactl failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("pactl exited with {status}"))
    }
}

pub fn set_mic_volume(source: &str, pct: u32) -> Result<(), String> {
    let clamped = pct.min(150);
    let arg = format!("{clamped}%");
    let status = Command::new("pactl")
        .args(["set-source-volume", source, &arg])
        .status()
        .map_err(|e| format!("pactl failed: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("pactl exited with {status}"))
    }
}
