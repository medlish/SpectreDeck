//! Where the window was when you closed it. Windows itself keeps track of that, even
//! while the window is maximized, so it is asked, and told again at the next start.
use serde::{Deserialize, Serialize};

/// In pixels of the screen: left, top, right, bottom.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place { pub rect: [i32; 4], pub max: bool }

#[cfg(windows)]
mod os {
    use super::Place;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::{Foundation::{HWND, RECT}, Graphics::Gdi::{MonitorFromRect, MONITOR_DEFAULTTONULL}, UI::WindowsAndMessaging::*};

    pub fn handle(w: &dyn HasWindowHandle) -> Option<isize> { match w.window_handle().ok()?.as_raw() { RawWindowHandle::Win32(h) => Some(h.hwnd.get()), _ => None } }
    fn read(h: isize) -> Option<WINDOWPLACEMENT> {
        let mut p: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        p.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        (unsafe { GetWindowPlacement(h as HWND, &mut p) } != 0).then_some(p)
    }
    pub fn get(h: isize) -> Option<Place> {
        let p = read(h)?;
        let r = p.rcNormalPosition;
        // Minimized, it remembers what it was before.
        let max = p.showCmd == SW_SHOWMAXIMIZED as u32 || p.showCmd == SW_SHOWMINIMIZED as u32 && p.flags & WPF_RESTORETOMAXIMIZED != 0;
        (r.right > r.left && r.bottom > r.top).then_some(Place { rect: [r.left, r.top, r.right, r.bottom], max })
    }
    /// Not where no screen is any more: its title bar has to be in reach.
    pub fn put(h: isize, to: Place, show: bool) {
        let [left, top, right, bottom] = to.rect;
        let bar = RECT { left: left + 60, top: top + 8, right: right - 60, bottom: top + 24 };
        if right - left < 200 || bottom - top < 150 || unsafe { MonitorFromRect(&bar, MONITOR_DEFAULTTONULL) }.is_null() { return; }
        let Some(mut p) = read(h) else { return };
        (p.flags, p.rcNormalPosition) = (0, RECT { left, top, right, bottom });
        p.showCmd = if show { SW_SHOWNORMAL } else { SW_HIDE } as u32;
        unsafe { SetWindowPlacement(h as HWND, &p); }
    }
}

/// The program's window, from its first picture on.
#[derive(Default)]
pub(super) struct Win { #[cfg(windows)] handle: Option<isize>, want: Option<Place>, seen: u32 }

impl Win {
    #[cfg(windows)]
    pub fn new(cc: &eframe::CreationContext, want: Option<Place>) -> Self {
        let handle = os::handle(cc);
        // Still hidden here, so nobody sees it move.
        if let (Some(h), Some(w)) = (handle, want) { os::put(h, w, false); }
        Self { handle, want, seen: 0 }
    }
    #[cfg(not(windows))]
    pub fn new(_: &eframe::CreationContext, want: Option<Place>) -> Self { Self { want, seen: 0 } }

    /// Maximizes it once it is on screen. Asked for before that, Windows makes it as
    /// large as the screen but leaves it an ordinary window.
    pub fn start(&mut self, ctx: &eframe::egui::Context, plain: bool) {
        if self.seen >= 3 { return; }
        self.seen += 1;
        ctx.request_repaint();
        if self.seen < 3 || plain { return; }
        #[cfg(windows)]
        if let (Some(h), Some(w)) = (self.handle, self.want) {
            // On a screen with another scaling, Windows resized it on its way there.
            if os::get(h).map_or(false, |p| p.rect != w.rect) { os::put(h, w, true); }
        }
        if self.want.map_or(true, |w| w.max) { ctx.send_viewport_cmd(eframe::egui::ViewportCommand::Maximized(true)); }
    }
    pub fn place(&self) -> Option<Place> {
        #[cfg(windows)]
        if self.seen >= 3 { return self.handle.and_then(os::get); }
        None
    }
}
