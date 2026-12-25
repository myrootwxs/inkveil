//! Windows 平台交互：窗口样式、光标/窗口位置、前台判断、全局鼠标滚轮钩子与消息框。
//!
//! 对应原 C# 版 `NativeMethods.cs` 与 `MainWindow.cs` 中的 Win32 相关逻辑。

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{LazyLock, Mutex};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::HiDpi::GetDpiForSystem;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetTopWindow, GetWindow,
    GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    MessageBoxW, SetWindowLongPtrW, SetWindowPos, SetWindowsHookExW, SystemParametersInfoW,
    UnhookWindowsHookEx, GWL_EXSTYLE, GW_HWNDNEXT, MB_ICONWARNING, MB_OK, MSLLHOOKSTRUCT,
    SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SPI_GETWORKAREA,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WH_MOUSE_LL,
    WM_MOUSEWHEEL, WS_EX_TRANSPARENT,
};

const VK_CONTROL: i32 = 0x11;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn contains(&self, point: Point) -> bool {
        point.x >= self.left && point.x < self.right && point.y >= self.top && point.y < self.bottom
    }

}

#[derive(Debug, Clone, Copy)]
pub struct WheelEvent {
    /// 与 WPF `MouseWheelEventArgs.Delta` 相同的滚轮增量（一格为 120）。
    pub delta: i32,
    pub control: bool,
}

static HOOK_HWND: AtomicIsize = AtomicIsize::new(0);
static HOOK_VISIBLE: AtomicBool = AtomicBool::new(false);
static HOOK_HAS_BOOK: AtomicBool = AtomicBool::new(false);
static HOOK_BLOCKED: AtomicBool = AtomicBool::new(false);
static HOOK_HANDLE: AtomicIsize = AtomicIsize::new(0);
static WHEEL_EVENTS: LazyLock<Mutex<VecDeque<WheelEvent>>> =
    LazyLock::new(|| Mutex::new(VecDeque::new()));

/// 更新低级钩子回调可读取的状态。每帧由界面线程调用。
pub fn update_hook_state(hwnd: isize, visible: bool, has_book: bool, blocked: bool) {
    HOOK_HWND.store(hwnd, Ordering::Relaxed);
    HOOK_VISIBLE.store(visible, Ordering::Relaxed);
    HOOK_HAS_BOOK.store(has_book, Ordering::Relaxed);
    HOOK_BLOCKED.store(blocked, Ordering::Relaxed);
}

/// 取出并清空自上次调用以来被钩子截获的滚轮事件。
pub fn take_wheel_events() -> Vec<WheelEvent> {
    let mut queue = WHEEL_EVENTS.lock().unwrap_or_else(|error| error.into_inner());
    queue.drain(..).collect()
}

pub fn is_hook_installed() -> bool {
    HOOK_HANDLE.load(Ordering::Relaxed) != 0
}

/// 安装全局低级鼠标钩子。必须与消息循环位于同一线程（egui 界面线程）。
pub fn install_mouse_wheel_hook() -> bool {
    if is_hook_installed() {
        return true;
    }
    // SAFETY: 回调不访问任何线程局部状态，所有跨回调状态均为原子量或互斥锁。
    let handle = unsafe {
        SetWindowsHookExW(
            WH_MOUSE_LL,
            Some(mouse_wheel_hook_proc),
            GetModuleHandleW(std::ptr::null()),
            0,
        )
    };
    if handle.is_null() {
        return false;
    }
    HOOK_HANDLE.store(handle as isize, Ordering::Relaxed);
    true
}

pub fn uninstall_mouse_wheel_hook() {
    let handle = HOOK_HANDLE.swap(0, Ordering::Relaxed);
    if handle != 0 {
        // SAFETY: 句柄来自成功的 SetWindowsHookExW 调用。
        unsafe {
            UnhookWindowsHookEx(handle as *mut core::ffi::c_void);
        }
    }
    HOOK_VISIBLE.store(false, Ordering::Relaxed);
    HOOK_HWND.store(0, Ordering::Relaxed);
    let mut queue = WHEEL_EVENTS.lock().unwrap_or_else(|error| error.into_inner());
    queue.clear();
}

unsafe extern "system" fn mouse_wheel_hook_proc(
    code: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if code >= 0 && wparam as u32 == WM_MOUSEWHEEL && lparam != 0 {
        // SAFETY: 低级鼠标钩子的 lParam 指向 MSLLHOOKSTRUCT。
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let delta = ((info.mouseData >> 16) & 0xFFFF) as u16 as i16 as i32;
        if delta != 0 {
            // SAFETY: GetKeyState 无指针参数。
            let control = (unsafe { GetKeyState(VK_CONTROL) } as u16 & 0x8000) != 0;
            let hwnd = HOOK_HWND.load(Ordering::Relaxed);
            let eligible = hwnd != 0
                && HOOK_VISIBLE.load(Ordering::Relaxed)
                && !HOOK_BLOCKED.load(Ordering::Relaxed)
                && (control || HOOK_HAS_BOOK.load(Ordering::Relaxed));
            if eligible {
                let point = Point {
                    x: info.pt.x,
                    y: info.pt.y,
                };
                if is_window_top_at_point(hwnd, point) {
                    if let Ok(mut queue) = WHEEL_EVENTS.lock() {
                        queue.push_back(WheelEvent { delta, control });
                    }
                    return 1;
                }
            }
        }
    }
    // SAFETY: 参数原样转发给下一个钩子。
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

pub fn get_cursor_position() -> Option<Point> {
    let mut point = POINT { x: 0, y: 0 };
    // SAFETY: point 是有效的输出缓冲区。
    let ok = unsafe { GetCursorPos(&mut point) };
    if ok != 0 {
        Some(Point {
            x: point.x,
            y: point.y,
        })
    } else {
        None
    }
}

pub fn get_window_rect(hwnd: isize) -> Option<Rect> {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    // SAFETY: hwnd 为调用方传入的有效窗口句柄，rect 为有效输出缓冲区。
    let ok = unsafe { GetWindowRect(hwnd as HWND, &mut rect) };
    if ok != 0 {
        Some(Rect {
            left: rect.left,
            top: rect.top,
            right: rect.right,
            bottom: rect.bottom,
        })
    } else {
        None
    }
}

pub fn is_minimized(hwnd: isize) -> bool {
    // SAFETY: hwnd 为有效窗口句柄。
    unsafe { IsIconic(hwnd as HWND) != 0 }
}

/// 切换点击穿透（`WS_EX_TRANSPARENT`），与原版 `SetClickThrough` 行为一致。
pub fn set_click_through(hwnd: isize, enabled: bool) {
    if hwnd == 0 {
        return;
    }
    // SAFETY: hwnd 为有效窗口句柄；只读写扩展样式位。
    unsafe {
        let style = GetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE);
        let mut new_style = style;
        if enabled {
            new_style |= WS_EX_TRANSPARENT as isize;
        } else {
            new_style &= !(WS_EX_TRANSPARENT as isize);
        }
        if new_style != style {
            SetWindowLongPtrW(hwnd as HWND, GWL_EXSTYLE, new_style);
            SetWindowPos(
                hwnd as HWND,
                std::ptr::null_mut(),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }
}

/// 当前前台窗口是否属于本进程。
pub fn is_foreground_from_current_process() -> bool {
    // SAFETY: 所有调用只读取窗口/进程标识。
    unsafe {
        let foreground = GetForegroundWindow();
        if foreground.is_null() {
            return false;
        }
        let mut process_id: u32 = 0;
        GetWindowThreadProcessId(foreground, &mut process_id);
        process_id == std::process::id()
    }
}

/// 从 Z 序顶端向下遍历，判断 `hwnd` 是否为 `point` 处最顶层的可见非透明窗口。
pub fn is_window_top_at_point(hwnd: isize, point: Point) -> bool {
    // SAFETY: 遍历顶层窗口列表，句柄为空时停止。
    unsafe {
        let target = hwnd as HWND;
        let mut current = GetTopWindow(std::ptr::null_mut());
        while !current.is_null() {
            if current == target {
                return true;
            }
            let style = GetWindowLongPtrW(current, GWL_EXSTYLE);
            if IsWindowVisible(current) != 0
                && (style as u64 & WS_EX_TRANSPARENT as u64) == 0
            {
                let mut rect = RECT {
                    left: 0,
                    top: 0,
                    right: 0,
                    bottom: 0,
                };
                if GetWindowRect(current, &mut rect) != 0
                    && point.x >= rect.left
                    && point.x < rect.right
                    && point.y >= rect.top
                    && point.y < rect.bottom
                {
                    return false;
                }
            }
            current = GetWindow(current, GW_HWNDNEXT);
        }
    }
    false
}

/// 显示原生警告消息框。
pub fn show_message_box(owner_hwnd: isize, title: &str, message: &str) {
    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let message_wide: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: 两个缓冲区均以 NUL 结尾，并在调用期间保持存活。
    unsafe {
        MessageBoxW(
            owner_hwnd as HWND,
            message_wide.as_ptr(),
            title_wide.as_ptr(),
            MB_OK | MB_ICONWARNING,
        );
    }
}

fn dpi_scale() -> f64 {
    // SAFETY: 无参数查询。
    let dpi = unsafe { GetDpiForSystem() };
    if dpi == 0 {
        1.0
    } else {
        dpi as f64 / 96.0
    }
}

/// 主显示器工作区（逻辑点），与原版 `SystemParameters.WorkArea` 对齐。
pub fn primary_work_area_logical() -> (f64, f64, f64, f64) {
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 1280,
        bottom: 720,
    };
    // SAFETY: rect 为有效的输出缓冲区。
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            &mut rect as *mut RECT as *mut core::ffi::c_void,
            0,
        )
    };
    let scale = dpi_scale();
    if ok == 0 {
        return (0.0, 0.0, 1280.0, 720.0);
    }
    (
        rect.left as f64 / scale,
        rect.top as f64 / scale,
        (rect.right - rect.left) as f64 / scale,
        (rect.bottom - rect.top) as f64 / scale,
    )
}

/// 整个虚拟桌面（所有显示器）的逻辑点边界。
pub fn virtual_screen_logical() -> (f64, f64, f64, f64) {
    let scale = dpi_scale();
    // SAFETY: 无指针参数查询。
    let (x, y, width, height) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN),
            GetSystemMetrics(SM_CYVIRTUALSCREEN),
        )
    };
    if width <= 0 || height <= 0 {
        return (0.0, 0.0, 1920.0, 1080.0);
    }
    (
        x as f64 / scale,
        y as f64 / scale,
        width as f64 / scale,
        height as f64 / scale,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_contains_matches_wpf_hit_testing_bounds() {
        let rect = Rect {
            left: -20,
            top: 10,
            right: 100,
            bottom: 80,
        };
        assert!(rect.contains(Point { x: -20, y: 10 }));
        assert!(rect.contains(Point { x: 0, y: 40 }));
        assert!(rect.contains(Point { x: 99, y: 79 }));
        // 右、下边界与 WPF Rect.Contains 一样不包含在矩形内。
        assert!(!rect.contains(Point { x: 100, y: 40 }));
        assert!(!rect.contains(Point { x: 0, y: 80 }));
        assert!(!rect.contains(Point { x: -21, y: 40 }));
        assert!(!rect.contains(Point { x: 0, y: 9 }));
    }
}
