use super::native::Bounds;
use ark_core::screen::VisibleControl;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio_util::sync::CancellationToken;
use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            CoUninitialize,
        },
        UI::Accessibility::*,
    },
    core::Interface,
};

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

fn interactive_kind(control: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
    [
        (UIA_ButtonControlTypeId, "button"),
        (UIA_CheckBoxControlTypeId, "checkbox"),
        (UIA_ComboBoxControlTypeId, "combo box"),
        (UIA_EditControlTypeId, "text input"),
        (UIA_HyperlinkControlTypeId, "link"),
        (UIA_ListItemControlTypeId, "list item"),
        (UIA_MenuItemControlTypeId, "menu item"),
        (UIA_RadioButtonControlTypeId, "radio button"),
        (UIA_SliderControlTypeId, "slider"),
        (UIA_SpinnerControlTypeId, "spinner"),
        (UIA_TabItemControlTypeId, "tab"),
        (UIA_TreeItemControlTypeId, "tree item"),
        (UIA_DataItemControlTypeId, "data item"),
        (UIA_SplitButtonControlTypeId, "split button"),
    ]
    .into_iter()
    .find_map(|(id, kind)| (id == control).then_some(kind))
}

fn normalized_center(bounds: Bounds, rect: windows::Win32::Foundation::RECT) -> Option<(u16, u16)> {
    let left = rect.left.max(bounds.left);
    let top = rect.top.max(bounds.top);
    let right = rect.right.min(bounds.left + bounds.width);
    let bottom = rect.bottom.min(bounds.top + bounds.height);
    if right <= left || bottom <= top {
        return None;
    }
    let x = ((i64::from(left + (right - left) / 2 - bounds.left) * 1000)
        / i64::from(bounds.width - 1))
    .clamp(0, 1000);
    let y = ((i64::from(top + (bottom - top) / 2 - bounds.top) * 1000)
        / i64::from(bounds.height - 1))
    .clamp(0, 1000);
    Some((x as u16, y as u16))
}

// This is supplemental grounding data. UI Automation can be unavailable for
// custom-drawn apps, and a time-limited traversal must never prevent vision.
pub fn controls(
    hwnd: usize,
    bounds: Bounds,
    cancellation: &CancellationToken,
) -> Vec<VisibleControl> {
    unsafe {
        if CoInitializeEx(None, COINIT_MULTITHREADED).is_err() {
            return Vec::new();
        }
    }
    let _apartment = Apartment;
    let result = (|| -> windows::core::Result<Vec<VisibleControl>> {
        let automation: IUIAutomation =
            unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)? };
        let timeouts: IUIAutomation2 = automation.cast()?;
        unsafe {
            timeouts.SetConnectionTimeout(300)?;
            timeouts.SetTransactionTimeout(500)?;
        }
        let root = unsafe { automation.ElementFromHandle(HWND(hwnd as *mut _))? };
        let walker = unsafe { automation.ControlViewWalker()? };
        let mut queue = VecDeque::from([root]);
        let mut result = Vec::new();
        let start = Instant::now();
        let mut visited = 0;
        while let Some(element) = queue.pop_front() {
            if cancellation.is_cancelled()
                || start.elapsed() > Duration::from_secs(2)
                || visited >= 120
                || result.len() >= 20
            {
                break;
            }
            visited += 1;
            if let Ok(kind) = unsafe { element.CurrentControlType() }
                && let Some(kind) = interactive_kind(kind)
                && unsafe { element.CurrentIsEnabled() }.is_ok_and(|v| v.as_bool())
                && unsafe { element.CurrentIsOffscreen() }.is_ok_and(|v| !v.as_bool())
                && let Ok(rect) = unsafe { element.CurrentBoundingRectangle() }
                && let Some((x, y)) = normalized_center(bounds, rect)
            {
                // Read labels only. Values, selection text, and password contents
                // are deliberately excluded from the model's accessibility data.
                let name = unsafe { element.CurrentName() }
                    .map(|value| value.to_string().chars().take(80).collect())
                    .unwrap_or_default();
                let focused =
                    unsafe { element.CurrentHasKeyboardFocus() }.is_ok_and(|v| v.as_bool());
                result.push(VisibleControl {
                    kind,
                    name,
                    x,
                    y,
                    focused,
                });
            }
            let mut child = unsafe { walker.GetFirstChildElement(&element) }.ok();
            while let Some(item) = child {
                if queue.len() + visited >= 120
                    || start.elapsed() > Duration::from_secs(2)
                    || cancellation.is_cancelled()
                {
                    break;
                }
                child = unsafe { walker.GetNextSiblingElement(&item) }.ok();
                queue.push_back(item);
            }
        }
        result.sort_by_key(|item| !item.focused);
        Ok(result)
    })();
    result.unwrap_or_default()
}
