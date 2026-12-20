use ark_core::screen::{Action, Key};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::{ffi::c_void, mem::size_of, ptr::null_mut, thread, time::Duration};
use tokio_util::sync::CancellationToken;
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, POINT, RECT},
    Graphics::Gdi::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Target {
    pub id: String,
    pub pid: u32,
    pub thread: u32,
    pub title: String,
}

impl Target {
    fn hwnd(&self) -> Result<HWND> {
        let handle = self
            .id
            .parse::<usize>()
            .map_err(|_| "Invalid window identifier.")? as HWND;
        let current = identify(handle).ok_or("The selected window is unavailable.")?;
        if current.pid != self.pid || current.thread != self.thread {
            return Err("The selected window changed identity.".into());
        }
        Ok(handle)
    }
}

fn identify(hwnd: HWND) -> Option<Target> {
    unsafe {
        if hwnd.is_null() || IsWindow(hwnd) == 0 || IsWindowVisible(hwnd) == 0 {
            return None;
        }
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(hwnd, &mut pid);
        if thread == 0 || pid == 0 || pid == std::process::id() {
            return None;
        }
        let mut name = [0u16; 512];
        let length = GetWindowTextW(hwnd, name.as_mut_ptr(), name.len() as i32);
        if length <= 0 {
            return None;
        }
        Some(Target {
            id: (hwnd as usize).to_string(),
            pid,
            thread,
            title: String::from_utf16_lossy(&name[..length as usize]),
        })
    }
}

unsafe extern "system" fn enumerate(hwnd: HWND, lparam: LPARAM) -> i32 {
    if let Some(target) = identify(hwnd) {
        // EnumWindows calls synchronously while this Vec is alive.
        unsafe { (&mut *(lparam as *mut Vec<Target>)).push(target) };
    }
    1
}

pub fn windows() -> Result<Vec<Target>> {
    let mut result: Vec<Target> = Vec::new();
    if unsafe { EnumWindows(Some(enumerate), &mut result as *mut Vec<Target> as LPARAM) } == 0 {
        return Err("Could not enumerate desktop windows.".into());
    }
    result.sort_by_key(|a| a.title.to_lowercase());
    Ok(result)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub(super) left: i32,
    pub(super) top: i32,
    pub(super) width: i32,
    pub(super) height: i32,
}

fn bounds(hwnd: HWND) -> Result<Bounds> {
    unsafe {
        let mut rect = RECT::default();
        let mut origin = POINT::default();
        if GetClientRect(hwnd, &mut rect) == 0 || ClientToScreen(hwnd, &mut origin) == 0 {
            return Err("Could not resolve window bounds.".into());
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if !(32..=7680).contains(&width)
            || !(32..=4320).contains(&height)
            || origin.x < vx
            || origin.y < vy
            || origin.x + width > vx + vw
            || origin.y + height > vy + vh
            || i64::from(width) * i64::from(height) > 16_000_000
        {
            return Err(
                "Move the entire selected window onto a visible monitor and try again.".into(),
            );
        }
        Ok(Bounds {
            left: origin.x,
            top: origin.y,
            width,
            height,
        })
    }
}

fn check_foreground(hwnd: HWND, token: &CancellationToken) -> Result<()> {
    if token.is_cancelled() || unsafe { GetAsyncKeyState(VK_ESCAPE as i32) } < 0 {
        return Err("Screen control stopped.".into());
    }
    if unsafe { GetForegroundWindow() } != hwnd {
        return Err("The selected window lost foreground focus. No input was sent.".into());
    }
    Ok(())
}

fn activate(target: &Target, token: &CancellationToken) -> Result<HWND> {
    if token.is_cancelled() {
        return Err("Screen control stopped.".into());
    }
    let hwnd = target.hwnd()?;
    unsafe {
        if IsIconic(hwnd) != 0 {
            ShowWindowAsync(hwnd, SW_RESTORE);
        }
        SetForegroundWindow(hwnd);
    }
    for _ in 0..20 {
        if token.is_cancelled() {
            return Err("Screen control stopped.".into());
        }
        if unsafe { GetForegroundWindow() } == hwnd && unsafe { IsIconic(hwnd) } == 0 {
            thread::sleep(Duration::from_millis(180));
            check_foreground(hwnd, token)?;
            return Ok(hwnd);
        }
        thread::sleep(Duration::from_millis(50));
    }
    Err("Windows denied foreground activation. Bring the target window forward and retry.".into())
}

struct CaptureDc {
    desktop: HDC,
    memory: HDC,
    bitmap: HBITMAP,
    previous: HGDIOBJ,
}

impl Drop for CaptureDc {
    fn drop(&mut self) {
        unsafe {
            if !self.previous.is_null() && !self.memory.is_null() {
                SelectObject(self.memory, self.previous);
            }
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap);
            }
            if !self.memory.is_null() {
                DeleteDC(self.memory);
            }
            if !self.desktop.is_null() {
                ReleaseDC(null_mut(), self.desktop);
            }
        }
    }
}

#[derive(Clone)]
pub struct Frame {
    pub title: String,
    pub bounds: Bounds,
    pub width: u32,
    pub height: u32,
    focus: Option<usize>,
    pub controls: Vec<ark_core::screen::VisibleControl>,
    rgb: Vec<u8>,
}

fn keyboard_focus(hwnd: HWND) -> Option<usize> {
    let mut info = GUITHREADINFO {
        cbSize: size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        let thread = GetWindowThreadProcessId(hwnd, null_mut());
        if thread == 0
            || GetGUIThreadInfo(thread, &mut info) == 0
            || info.hwndFocus.is_null()
            || GetAncestor(info.hwndFocus, GA_ROOT) != hwnd
        {
            return None;
        }
        Some(info.hwndFocus as usize)
    }
}

impl Frame {
    pub fn control_for(&self, action: &Action) -> Option<ark_core::screen::VisibleControl> {
        if let Some((x, y)) = action.point() {
            self.controls
                .iter()
                .filter(|control| control.x.abs_diff(x) <= 80 && control.y.abs_diff(y) <= 80)
                .min_by_key(|control| {
                    u32::from(control.x.abs_diff(x)).pow(2)
                        + u32::from(control.y.abs_diff(y)).pow(2)
                })
                .cloned()
        } else {
            self.controls
                .iter()
                .find(|control| control.focused)
                .cloned()
        }
    }
    pub fn png(&self) -> Result<String> {
        let mut bytes = Vec::new();
        {
            let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder
                .write_header()
                .map_err(|_| "Could not encode screenshot.")?;
            writer
                .write_image_data(&self.rgb)
                .map_err(|_| "Could not encode screenshot.")?;
        }
        Ok(STANDARD.encode(bytes))
    }

    fn point(&self, x: u16, y: u16) -> POINT {
        POINT {
            x: self.bounds.left + (i32::from(x) * (self.bounds.width - 1) + 500) / 1000,
            y: self.bounds.top + (i32::from(y) * (self.bounds.height - 1) + 500) / 1000,
        }
    }

    fn matches(&self, other: &Self, point: Option<(u16, u16)>) -> bool {
        if self.bounds != other.bounds
            || self.title != other.title
            || self.width != other.width
            || self.height != other.height
        {
            return false;
        }
        let different = |a: &[u8], b: &[u8]| a.iter().zip(b).any(|(x, y)| x.abs_diff(*y) > 35);
        let changed = self
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .zip(other.rgb.as_chunks::<3>().0)
            .filter(|(a, b)| different(*a, *b))
            .count();
        // Tolerate small caret/animation changes, but refuse changes to the overall layout.
        if changed * 100 > self.width as usize * self.height as usize * 2 {
            return false;
        }
        if let Some((x, y)) = point {
            let x = i32::from(x) * (self.width as i32 - 1) / 1000;
            let y = i32::from(y) * (self.height as i32 - 1) / 1000;
            let mut changed = 0;
            let mut total = 0;
            for py in (y - 18).max(0)..=(y + 18).min(self.height as i32 - 1) {
                for px in (x - 18).max(0)..=(x + 18).min(self.width as i32 - 1) {
                    let i = (py as usize * self.width as usize + px as usize) * 3;
                    total += 1;
                    changed += usize::from(different(&self.rgb[i..i + 3], &other.rgb[i..i + 3]));
                }
            }
            if changed * 100 > total * 5 {
                return false;
            }
        }
        true
    }
}

fn screenshot(hwnd: HWND, token: &CancellationToken) -> Result<Frame> {
    check_foreground(hwnd, token)?;
    let bounds = bounds(hwnd)?;
    let title = identify(hwnd).ok_or("The window disappeared.")?.title;
    // Reject obstructed windows before recording the visible client area.
    for (x, y) in [(0, 0), (1000, 0), (0, 1000), (1000, 1000), (500, 500)] {
        let point = POINT {
            x: bounds.left + x * (bounds.width - 1) / 1000,
            y: bounds.top + y * (bounds.height - 1) / 1000,
        };
        if unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) } != hwnd {
            return Err(
                "The selected window is obstructed or spans an unavailable display area.".into(),
            );
        }
    }
    let mut dc = CaptureDc {
        desktop: null_mut(),
        memory: null_mut(),
        bitmap: null_mut(),
        previous: null_mut(),
    };
    let mut bits: *mut c_void = null_mut();
    unsafe {
        dc.desktop = GetDC(null_mut());
        if dc.desktop.is_null() {
            return Err("Could not open desktop capture.".into());
        }
        dc.memory = CreateCompatibleDC(dc.desktop);
        if dc.memory.is_null() {
            return Err("Could not allocate screenshot context.".into());
        }
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = bounds.width;
        info.bmiHeader.biHeight = -bounds.height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        info.bmiHeader.biCompression = BI_RGB;
        dc.bitmap = CreateDIBSection(dc.desktop, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if dc.bitmap.is_null() || bits.is_null() {
            return Err("Could not allocate screenshot pixels.".into());
        }
        dc.previous = SelectObject(dc.memory, dc.bitmap);
        if dc.previous.is_null()
            || BitBlt(
                dc.memory,
                0,
                0,
                bounds.width,
                bounds.height,
                dc.desktop,
                bounds.left,
                bounds.top,
                SRCCOPY | CAPTUREBLT,
            ) == 0
        {
            return Err("Windows screen capture failed.".into());
        }
        GdiFlush();
    }
    check_foreground(hwnd, token)?;
    let pixels = unsafe {
        std::slice::from_raw_parts(
            bits.cast::<u8>(),
            bounds.width as usize * bounds.height as usize * 4,
        )
    };
    let scale = (1280.0 / f64::from(bounds.width))
        .min(900.0 / f64::from(bounds.height))
        .min(1.0);
    let width = (f64::from(bounds.width) * scale).round() as u32;
    let height = (f64::from(bounds.height) * scale).round() as u32;
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for y in 0..height {
        for x in 0..width {
            let sx = x as usize * bounds.width as usize / width as usize;
            let sy = y as usize * bounds.height as usize / height as usize;
            let i = (sy * bounds.width as usize + sx) * 4;
            rgb.extend_from_slice(&[pixels[i + 2], pixels[i + 1], pixels[i]]);
        }
    }
    if rgb.iter().all(|&value| value == 0) {
        return Err(
            "The target returned a black screenshot. Protected windows cannot be controlled."
                .into(),
        );
    }
    Ok(Frame {
        title,
        bounds,
        width,
        height,
        focus: keyboard_focus(hwnd),
        controls: Vec::new(),
        rgb,
    })
}

pub fn observe(target: &Target, token: &CancellationToken) -> Result<Frame> {
    let hwnd = activate(target, token)?;
    let mut frame = screenshot(hwnd, token)?;
    frame.controls = super::accessibility::controls(hwnd as usize, frame.bounds, token);
    check_foreground(hwnd, token)?;
    Ok(frame)
}

fn mouse(flags: u32, data: u32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: flags,
                mouseData: data,
                ..Default::default()
            },
        },
    }
}

fn keyboard(vk: u16, scan: u16, flags: u32) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                ..Default::default()
            },
        },
    }
}

fn key_inputs(key: &Key) -> Vec<INPUT> {
    let (vk, ctrl) = match key {
        Key::Enter => (VK_RETURN, false),
        Key::Tab => (VK_TAB, false),
        Key::Escape => (VK_ESCAPE, false),
        Key::Backspace => (VK_BACK, false),
        Key::Delete => (VK_DELETE, false),
        Key::Up => (VK_UP, false),
        Key::Down => (VK_DOWN, false),
        Key::Left => (VK_LEFT, false),
        Key::Right => (VK_RIGHT, false),
        Key::Home => (VK_HOME, false),
        Key::End => (VK_END, false),
        Key::PageUp => (VK_PRIOR, false),
        Key::PageDown => (VK_NEXT, false),
        Key::CtrlA => (b'A' as u16, true),
        Key::CtrlF => (b'F' as u16, true),
        Key::CtrlS => (b'S' as u16, true),
        Key::CtrlZ => (b'Z' as u16, true),
    };
    let mut inputs = Vec::new();
    if ctrl {
        inputs.push(keyboard(VK_CONTROL, 0, 0));
    }
    inputs.push(keyboard(vk, 0, 0));
    inputs.push(keyboard(vk, 0, KEYEVENTF_KEYUP));
    if ctrl {
        inputs.push(keyboard(VK_CONTROL, 0, KEYEVENTF_KEYUP));
    }
    inputs
}

pub fn apply(
    target: &Target,
    approved: &Frame,
    action: &Action,
    token: &CancellationToken,
) -> Result<Option<Frame>> {
    action.validate()?;
    let hwnd = activate(target, token)?;
    let current = screenshot(hwnd, token)?;
    if !approved.matches(&current, action.point()) {
        return Err(
            "The window changed since approval. Observe it again before sending input.".into(),
        );
    }
    let keyboard_action = matches!(action, Action::Type { .. } | Action::Press { .. });
    if keyboard_action && (current.focus.is_none() || approved.focus != current.focus) {
        return Err("Keyboard focus changed since observation. Observe the target again.".into());
    }
    if let Some((x, y)) = action.point() {
        let p = current.point(x, y);
        if unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) } != hwnd {
            return Err("Another window covers the approved action point.".into());
        }
        if unsafe { SetCursorPos(p.x, p.y) } == 0 {
            return Err("Windows denied cursor positioning.".into());
        }
        check_foreground(hwnd, token)?;
        if unsafe { GetAncestor(WindowFromPoint(p), GA_ROOT) } != hwnd {
            return Err("The target at the approved action point changed.".into());
        }
    }
    let inputs = match action {
        Action::Click { .. } => vec![mouse(MOUSEEVENTF_LEFTDOWN, 0), mouse(MOUSEEVENTF_LEFTUP, 0)],
        Action::DoubleClick { .. } => vec![
            mouse(MOUSEEVENTF_LEFTDOWN, 0),
            mouse(MOUSEEVENTF_LEFTUP, 0),
            mouse(MOUSEEVENTF_LEFTDOWN, 0),
            mouse(MOUSEEVENTF_LEFTUP, 0),
        ],
        Action::RightClick { .. } => vec![
            mouse(MOUSEEVENTF_RIGHTDOWN, 0),
            mouse(MOUSEEVENTF_RIGHTUP, 0),
        ],
        Action::Scroll { lines, .. } => {
            vec![mouse(MOUSEEVENTF_WHEEL, (i32::from(*lines) * 120) as u32)]
        }
        Action::Type { text } => text
            .encode_utf16()
            .flat_map(|unit| {
                [
                    keyboard(0, unit, KEYEVENTF_UNICODE),
                    keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
                ]
            })
            .collect(),
        Action::Press { key } => key_inputs(key),
        Action::Done | Action::Blocked => {
            return Err("A terminal decision cannot execute input.".into());
        }
    };
    // Avoid mixing injected input with a user's held modifiers or mouse buttons.
    for key in [
        VK_CONTROL, VK_SHIFT, VK_MENU, VK_LWIN, VK_RWIN, VK_LBUTTON, VK_RBUTTON,
    ] {
        if unsafe { GetAsyncKeyState(key as i32) } < 0 {
            return Err("Release held keys and mouse buttons before approving input.".into());
        }
    }
    check_foreground(hwnd, token)?;
    if keyboard_action && keyboard_focus(hwnd) != current.focus {
        return Err("Keyboard focus changed before input. Observe the target again.".into());
    }
    if let Some((x, y)) = action.point() {
        let expected = current.point(x, y);
        let mut actual = POINT::default();
        if unsafe { GetCursorPos(&mut actual) } == 0
            || expected.x != actual.x
            || expected.y != actual.y
            || unsafe { GetAncestor(WindowFromPoint(actual), GA_ROOT) } != hwnd
        {
            return Err("The pointer moved away from the approved target.".into());
        }
    }
    if unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    } != inputs.len() as u32
    {
        return Err(
            "Windows did not accept the complete input. Inspect the target before retrying.".into(),
        );
    }
    thread::sleep(Duration::from_millis(400));
    // Input was delivered. A modal or foreground transition is an observable outcome, not a retry.
    let frame = screenshot(hwnd, token).ok().map(|mut frame| {
        frame.controls = super::accessibility::controls(hwnd as usize, frame.bounds, token);
        frame
    });
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stale_layout_or_changed_target_region_is_rejected() {
        let bounds = Bounds {
            left: -200,
            top: 100,
            width: 100,
            height: 100,
        };
        let original = Frame {
            title: "Test".into(),
            bounds,
            width: 100,
            height: 100,
            focus: None,
            controls: Vec::new(),
            rgb: vec![100; 30_000],
        };
        assert_eq!(original.point(1000, 1000).x, -101);
        assert_eq!(original.point(1000, 1000).y, 199);
        let mut changed = original.clone();
        changed.rgb.fill(200);
        assert!(!original.matches(&changed, Some((500, 500))));
        let mut moved = original.clone();
        moved.bounds.left += 1;
        assert!(!original.matches(&moved, None));
        assert!(original.matches(&original, None));
    }
}
