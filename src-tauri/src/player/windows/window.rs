use super::protocol::Rect;
use std::time::Duration;
use tauri::{AppHandle, Manager};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    ClientToScreen, GetMonitorInfoW, MonitorFromWindow, ScreenToClient, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::SystemServices::SS_BLACKRECT;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DestroyWindow, GetClientRect, GetSystemMetrics, IsWindow, SetWindowPos,
    ShowWindow, HWND_TOP, HWND_TOPMOST, SM_CXSCREEN, SM_CYSCREEN, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    SW_HIDE, WINDOW_STYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
};

#[derive(Clone, Copy, Debug, PartialEq)]
struct OwnerGeometry {
    origin: POINT,
    width: i32,
    height: i32,
}

pub struct VideoWindow {
    hwnd: HWND,
    owner: HWND,
    rect: Rect,
    saved_rect: Rect,
    fullscreen: bool,
    last_owner: Option<OwnerGeometry>,
    follow_owner_size: bool,
    visible: bool,
}

impl VideoWindow {
    pub fn new(
        app: &AppHandle,
        label: &str,
        requested_rect: Option<Rect>,
        fullscreen: bool,
    ) -> Result<Self, String> {
        let owner: HWND = app
            .get_webview_window(label)
            .and_then(|window| window.hwnd().ok())
            .map(|hwnd| HWND(hwnd.0.cast()))
            .filter(|hwnd| !hwnd.is_invalid())
            .ok_or_else(|| format!("native player window '{label}' is unavailable"))?;
        let follow_owner_size = requested_rect.is_none();
        let rect = requested_rect
            .map(|rect| self_to_screen(Some(owner), rect))
            .transpose()?
            .unwrap_or_else(|| default_rect(Some(owner)));
        let class = wide("STATIC");
        let title = wide("Lampa native video");
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                PCWSTR(class.as_ptr()),
                PCWSTR(title.as_ptr()),
                WINDOW_STYLE(WS_POPUP.0 | SS_BLACKRECT.0),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                Some(owner),
                None,
                None,
                None,
            )
        }
        .map_err(|error| format!("cannot create native video window: {error}"))?;
        let guard = WindowGuard(hwnd);
        let mut window = Self {
            hwnd,
            owner,
            saved_rect: rect,
            rect,
            fullscreen: false,
            last_owner: owner_geometry(Some(owner)),
            follow_owner_size,
            visible: false,
        };
        if fullscreen {
            window.set_fullscreen(true)?;
        } else {
            window.move_to(rect, HWND_TOP)?;
        }
        std::mem::forget(guard);
        Ok(window)
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn show(&mut self) -> Result<(), String> {
        let insert_after = if self.fullscreen {
            HWND_TOPMOST
        } else {
            HWND_TOP
        };
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(insert_after),
                self.rect.x,
                self.rect.y,
                self.rect.width,
                self.rect.height,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
            .map_err(|error| format!("cannot show native video window: {error}"))?;
        }
        self.visible = true;
        Ok(())
    }

    pub fn hide(&mut self) {
        if self.visible && !self.hwnd.is_invalid() {
            unsafe {
                ShowWindow(self.hwnd, SW_HIDE);
            }
        }
        self.visible = false;
    }

    pub fn set_rect(&mut self, rect: Rect) -> Result<Rect, String> {
        let screen_rect = self_to_screen(Some(self.owner), rect)?;
        if self.fullscreen {
            self.set_fullscreen(false)?;
        }
        self.follow_owner_size = false;
        self.saved_rect = screen_rect;
        self.move_to(screen_rect, HWND_TOP)?;
        Ok(screen_rect)
    }

    pub fn set_fullscreen(&mut self, enabled: bool) -> Result<(), String> {
        if enabled == self.fullscreen {
            return Ok(());
        }
        if enabled {
            self.saved_rect = self.rect;
            let fullscreen_rect = monitor_rect(self.owner).unwrap_or(self.rect);
            self.move_to(fullscreen_rect, HWND_TOPMOST)?;
            self.fullscreen = true;
        } else {
            self.move_to(self.saved_rect, HWND_TOP)?;
            self.fullscreen = false;
        }
        Ok(())
    }

    pub fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    pub fn rect(&self) -> Rect {
        self.rect
    }

    pub fn client_rect(&self) -> Option<Rect> {
        let mut point = POINT {
            x: self.rect.x,
            y: self.rect.y,
        };
        if !unsafe { ScreenToClient(self.owner, &mut point) }.as_bool() {
            return None;
        }
        Some(Rect {
            x: point.x,
            y: point.y,
            ..self.rect
        })
    }

    /// Returns `false` after the owning WebView has gone away.
    pub fn sync_owner(&mut self) -> Result<bool, String> {
        let owner = self.owner;
        if unsafe { IsWindow(Some(owner)) }.0 == 0 {
            self.hide();
            return Ok(false);
        }
        let Some(current) = owner_geometry(Some(owner)) else {
            self.hide();
            return Ok(false);
        };
        let previous = self.last_owner;
        let mut restored = self.saved_rect;
        if let Some(previous) = previous {
            let dx = current.origin.x.saturating_sub(previous.origin.x);
            let dy = current.origin.y.saturating_sub(previous.origin.y);
            restored.x = restored.x.saturating_add(dx);
            restored.y = restored.y.saturating_add(dy);
            if self.follow_owner_size
                && previous.width > 0
                && previous.height > 0
                && (current.width != previous.width || current.height != previous.height)
            {
                let relative_x = restored.x.saturating_sub(current.origin.x);
                let relative_y = restored.y.saturating_sub(current.origin.y);
                restored = Rect {
                    x: current.origin.x.saturating_add(scale(
                        relative_x,
                        previous.width,
                        current.width,
                    )),
                    y: current.origin.y.saturating_add(scale(
                        relative_y,
                        previous.height,
                        current.height,
                    )),
                    width: scale(restored.width, previous.width, current.width).clamp(1, 16_384),
                    height: scale(restored.height, previous.height, current.height)
                        .clamp(1, 16_384),
                };
            }
        }
        self.saved_rect = restored;
        let next = if self.fullscreen {
            monitor_rect(owner).unwrap_or(self.rect)
        } else {
            restored
        };
        if previous != Some(current) || next != self.rect {
            self.move_to(
                next,
                if self.fullscreen {
                    HWND_TOPMOST
                } else {
                    HWND_TOP
                },
            )?;
        }
        self.last_owner = Some(current);
        Ok(true)
    }

    fn move_to(&mut self, rect: Rect, insert_after: HWND) -> Result<(), String> {
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(insert_after),
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                SWP_NOACTIVATE,
            )
            .map_err(|error| format!("cannot position native video window: {error}"))?;
        }
        self.rect = rect;
        Ok(())
    }
}

struct WindowGuard(HWND);

impl Drop for WindowGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

impl Drop for VideoWindow {
    fn drop(&mut self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn self_to_screen(owner: Option<HWND>, rect: Rect) -> Result<Rect, String> {
    let Some(owner) = owner else {
        return Ok(rect);
    };
    let mut point = POINT {
        x: rect.x,
        y: rect.y,
    };
    unsafe { ClientToScreen(owner, &mut point) }
        .ok()
        .map_err(|error| format!("cannot translate video rectangle: {error}"))?;
    Ok(Rect {
        x: point.x,
        y: point.y,
        ..rect
    })
}

fn owner_geometry(owner: Option<HWND>) -> Option<OwnerGeometry> {
    let owner = owner?;
    let mut client = RECT::default();
    let mut origin = POINT::default();
    unsafe {
        if GetClientRect(owner, &mut client).is_err()
            || !ClientToScreen(owner, &mut origin).as_bool()
        {
            return None;
        }
    }
    Some(OwnerGeometry {
        origin,
        width: client.right - client.left,
        height: client.bottom - client.top,
    })
}

fn owner_origin(owner: Option<HWND>) -> Option<POINT> {
    owner_geometry(owner).map(|geometry| geometry.origin)
}

fn scale(value: i32, previous: i32, current: i32) -> i32 {
    if previous <= 0 {
        return value;
    }
    (i64::from(value) * i64::from(current) / i64::from(previous))
        .clamp(i32::MIN as i64, i32::MAX as i64) as i32
}

fn default_rect(owner: Option<HWND>) -> Rect {
    let client_size = owner.and_then(|owner| {
        let mut rect = RECT::default();
        if unsafe { GetClientRect(owner, &mut rect) }.is_err() {
            return None;
        }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        (width > 0 && height > 0).then_some((width, height))
    });
    let (client_width, client_height) = client_size.unwrap_or_else(|| unsafe {
        (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN))
    });
    let width = (i64::from(client_width.max(320)) * 4 / 5).clamp(1, 16_384) as i32;
    let height = (i64::from(client_height.max(240)) * 4 / 5).clamp(1, 16_384) as i32;
    let (x, y) = if let Some(origin) = owner_origin(owner) {
        (
            origin.x + client_width.saturating_sub(width) / 2,
            origin.y + client_height.saturating_sub(height) / 2,
        )
    } else {
        (
            client_width.saturating_sub(width) / 2,
            client_height.saturating_sub(height) / 2,
        )
    };
    Rect {
        x,
        y,
        width,
        height,
    }
}

fn monitor_rect(hwnd: HWND) -> Option<Rect> {
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    if monitor.is_invalid() {
        return None;
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return None;
    }
    Some(Rect {
        x: info.rcMonitor.left,
        y: info.rcMonitor.top,
        width: info.rcMonitor.right - info.rcMonitor.left,
        height: info.rcMonitor.bottom - info.rcMonitor.top,
    })
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn owner_sync_interval() -> Duration {
    Duration::from_millis(250)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scaling_is_bounded_and_handles_a_minimized_owner() {
        assert_eq!(scale(100, 200, 400), 200);
        assert_eq!(scale(i32::MAX, 1, 2), i32::MAX);
        assert_eq!(scale(100, 0, 200), 100);
    }
}
