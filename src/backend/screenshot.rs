use crate::events::{UiEvent, UiSender};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub struct ScreenshotWatcher {
    running: Arc<AtomicBool>,
}

impl ScreenshotWatcher {
    pub fn new() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn start(&self, ui: UiSender) {
        if self.running.swap(true, Ordering::SeqCst) {
            return;
        }
        let running = Arc::clone(&self.running);

        std::thread::spawn(move || {
            let watch_dirs: Vec<PathBuf> = screenshot_base_dirs()
                .into_iter()
                .filter(|d| d.exists())
                .collect();
            if watch_dirs.is_empty() {
                return;
            }

            let mut known_files: HashSet<PathBuf> = HashSet::new();
            let mut dir_mtimes: Vec<Option<std::time::SystemTime>> =
                Vec::with_capacity(watch_dirs.len());
            for dir in &watch_dirs {
                dir_mtimes.push(dir.metadata().ok().and_then(|m| m.modified().ok()));
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        known_files.insert(entry.path());
                    }
                }
            }
            let mut last_full_scan = std::time::Instant::now();

            while running.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1200));
                let periodic_due = last_full_scan.elapsed() >= Duration::from_secs(15);
                if periodic_due {
                    last_full_scan = std::time::Instant::now();
                }
                for (idx, dir) in watch_dirs.iter().enumerate() {
                    let cur_mtime = dir.metadata().ok().and_then(|m| m.modified().ok());
                    if !periodic_due && cur_mtime.is_some() && cur_mtime == dir_mtimes[idx] {
                        continue;
                    }
                    dir_mtimes[idx] = cur_mtime;
                    if let Ok(entries) = std::fs::read_dir(dir) {
                        for entry in entries.flatten() {
                            let path = entry.path();
                            let ext = path
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("")
                                .to_lowercase();
                            if !is_screenshot_ext(&ext) {
                                continue;
                            }
                            if !known_files.contains(&path) && wait_for_file_stable(&path) {
                                known_files.insert(path.clone());
                                ui.send(UiEvent::ScreenshotNew(
                                    path.to_string_lossy().to_string(),
                                ));
                            }
                        }
                    }
                }
            }
        });
    }
}

fn wait_for_file_stable(path: &Path) -> bool {
    let mut last_size = 0u64;
    for _ in 0..15 {
        std::thread::sleep(Duration::from_millis(150));
        if let Ok(meta) = path.metadata() {
            let sz = meta.len();
            if sz > 0 && sz == last_size {
                return true;
            }
            last_size = sz;
        }
    }
    last_size > 0
}

pub fn screenshot_base_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(user_profile) = std::env::var("USERPROFILE") {
        dirs.push(PathBuf::from(user_profile).join("Pictures").join("Screenshots"));
    }
    if let Ok(one_drive) = std::env::var("OneDrive") {
        let p = PathBuf::from(one_drive).join("Pictures").join("Screenshots");
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    }
    dirs
}

fn is_screenshot_ext(ext: &str) -> bool {
    matches!(ext.to_lowercase().as_str(), "png" | "jpg" | "jpeg")
}

fn strip_verbatim_prefix(p: PathBuf) -> PathBuf {
    let s = p.as_os_str().to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{}", rest));
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(rest);
    }
    p
}

pub fn validate_screenshot_path(raw: &str) -> Result<PathBuf, String> {
    if raw.is_empty() {
        return Err("empty screenshot path".to_string());
    }
    let target = std::fs::canonicalize(raw)
        .map_err(|e| format!("screenshot path not found: {} ({})", raw, e))?;
    let canonical_bases: Vec<PathBuf> = screenshot_base_dirs()
        .iter()
        .filter_map(|b| std::fs::canonicalize(b).ok())
        .collect();
    if canonical_bases.is_empty() {
        return Err("no Screenshots directory available".to_string());
    }
    if !canonical_bases.iter().any(|b| target.starts_with(b)) {
        return Err("screenshot path escapes the Screenshots directory".to_string());
    }
    let ext = target.extension().and_then(|e| e.to_str()).unwrap_or("");
    if !is_screenshot_ext(ext) {
        return Err(format!("not a screenshot extension: {}", ext));
    }
    Ok(target)
}

pub fn sanitize_filename(name: &str) -> Result<String, String> {
    let cleaned = name.trim();
    if cleaned.is_empty() {
        return Err("filename is empty".to_string());
    }
    if cleaned.contains('/')
        || cleaned.contains('\\')
        || cleaned.contains("..")
        || cleaned.contains(':')
        || cleaned.contains('\0')
    {
        return Err("filename contains path separators or traversal".to_string());
    }
    if Path::new(cleaned).file_name().and_then(|f| f.to_str()) != Some(cleaned) {
        return Err("filename is not a single plain name".to_string());
    }
    if cleaned.ends_with('.') || cleaned.ends_with(' ') {
        return Err("filename ends with '.' or space".to_string());
    }
    let stem = cleaned.split('.').next().unwrap_or("").to_uppercase();
    if matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return Err("filename is a reserved device name".to_string());
    }
    Ok(cleaned.to_string())
}

pub fn discard_screenshot(path: &str) -> Result<bool, String> {
    if path.is_empty() {
        return Ok(false);
    }
    let valid = validate_screenshot_path(path)?;
    std::fs::remove_file(&valid).map_err(|e| format!("Failed to delete screenshot: {}", e))?;
    Ok(true)
}

pub fn rename_screenshot(path: &str, new_name: &str) -> Result<String, String> {
    let old_p = validate_screenshot_path(path)?;
    let name = sanitize_filename(new_name)?;
    let ext = old_p.extension().and_then(|e| e.to_str()).unwrap_or("");
    let new_filename = if ext.is_empty() || name.ends_with(&format!(".{}", ext)) {
        name
    } else {
        format!("{}.{}", name, ext)
    };
    let parent = old_p
        .parent()
        .ok_or_else(|| "screenshot has no parent directory".to_string())?;
    let new_path = parent.join(new_filename);
    std::fs::rename(&old_p, &new_path)
        .map_err(|e| format!("Failed to rename screenshot: {}", e))?;
    Ok(strip_verbatim_prefix(new_path).to_string_lossy().to_string())
}

pub(crate) fn bgra_to_rgb_pixels(bgra: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((bgra.len() / 4) * 3);
    for px in bgra.chunks_exact(4) {
        rgb.push(px[2]);
        rgb.push(px[1]);
        rgb.push(px[0]);
    }
    rgb
}

fn prune_old_screen_ai_files(dir: &Path, keep: usize) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let name = p.file_name()?.to_str()?;
            if name.starts_with("screen-ai-") && name.ends_with(".png") {
                let mt = e
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .unwrap_or(std::time::UNIX_EPOCH);
                Some((mt, p))
            } else {
                None
            }
        })
        .collect();
    if files.len() <= keep {
        return;
    }
    files.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in files.into_iter().skip(keep) {
        let _ = std::fs::remove_file(p);
    }
}

/// Captures the active monitor silently via Win32 GDI `BitBlt(..., SRCCOPY)` (without `CAPTUREBLT`,
/// zero screen flash/overlay) and saves a crisp PNG under `%APPDATA%\SelaBar\cache\` so `ScreenshotWatcher`
/// never fires a duplicate Capture card.
pub fn capture_fullscreen_silent() -> Result<(String, u64), String> {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Foundation::POINT;
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC,
        GetMonitorInfoW, MonitorFromPoint, ReleaseDC, SelectObject, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        SRCCOPY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetCursorPos, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN,
    };

    let (mon_x, mon_y, mon_w, mon_h) = unsafe {
        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !hmon.0.is_null() && GetMonitorInfoW(hmon, &mut mi).as_bool() {
            let r = mi.rcMonitor;
            (r.left, r.top, (r.right - r.left).max(1), (r.bottom - r.top).max(1))
        } else {
            (
                0,
                0,
                GetSystemMetrics(SM_CXSCREEN).max(1),
                GetSystemMetrics(SM_CYSCREEN).max(1),
            )
        }
    };

    let bgra_bytes = unsafe {
        let screen_dc = GetDC(None);
        if screen_dc.is_invalid() {
            return Err("GetDC(None) gagal".to_string());
        }
        let mem_dc = CreateCompatibleDC(Some(screen_dc));
        if mem_dc.is_invalid() {
            let _ = ReleaseDC(None, screen_dc);
            return Err("CreateCompatibleDC gagal".to_string());
        }

        let mut bmi = BITMAPINFO::default();
        bmi.bmiHeader = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: mon_w,
            biHeight: -mon_h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp_res = CreateDIBSection(Some(screen_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0);
        let Ok(bmp) = bmp_res else {
            let _ = DeleteDC(mem_dc);
            let _ = ReleaseDC(None, screen_dc);
            return Err("CreateDIBSection gagal".to_string());
        };
        let old = SelectObject(mem_dc, bmp.into());
        let blit_res = BitBlt(
            mem_dc,
            0,
            0,
            mon_w,
            mon_h,
            Some(screen_dc),
            mon_x,
            mon_y,
            SRCCOPY,
        );

        let copied = if blit_res.is_ok() && !bits.is_null() {
            let byte_len = (mon_w as usize) * (mon_h as usize) * 4;
            let slice = std::slice::from_raw_parts(bits as *const u8, byte_len);
            Ok(bgra_to_rgb_pixels(slice))
        } else {
            Err("BitBlt gagal menangkap layar".to_string())
        };

        let _ = SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
        let _ = ReleaseDC(None, screen_dc);
        copied?
    };

    let img = image::RgbImage::from_raw(mon_w as u32, mon_h as u32, bgra_bytes)
        .ok_or_else(|| "Buffer RGB layar tidak valid".to_string())?;

    let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    let cache_dir = PathBuf::from(&app_data).join("SelaBar").join("cache");
    std::fs::create_dir_all(&cache_dir)
        .map_err(|e| format!("Gagal membuat folder cache layar: {}", e))?;
    prune_old_screen_ai_files(&cache_dir, 4);

    let file_path = cache_dir.join(format!("screen-ai-{}.png", crate::state::now_unix_ms()));
    img.save_with_format(&file_path, image::ImageFormat::Png)
        .map_err(|e| format!("Gagal menyimpan PNG layar: {}", e))?;

    let size_bytes = file_path.metadata().map(|m| m.len()).unwrap_or(0);
    Ok((
        strip_verbatim_prefix(file_path).to_string_lossy().to_string(),
        size_bytes,
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn bgra_to_rgb_swaps_channels_correctly() {
        let bgra = vec![10u8, 20, 30, 255, 1, 2, 3, 128];
        let rgb = super::bgra_to_rgb_pixels(&bgra);
        assert_eq!(rgb, vec![30, 20, 10, 3, 2, 1]);
    }
}
