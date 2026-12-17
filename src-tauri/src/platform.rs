//! Platform-specific helpers. Real implementations exist for Windows; other
//! platforms get safe fallbacks so the app still builds and runs for development.

use crate::error::{fail, Res};

/// Named objects Roblox uses to enforce a single running client. Holding them
/// before Roblox starts lets several clients run at once.
#[allow(dead_code)]
const SINGLETON_NAMES: [&str; 2] = ["ROBLOX_singletonMutex", "ROBLOX_singletonEvent"];

/// Process names of the Roblox player across platforms.
pub fn is_roblox_process(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "robloxplayerbeta.exe" || n == "robloxplayerbeta" || n == "robloxplayer"
}

#[cfg(any(windows, feature = "wincheck"))]
mod imp {
    use super::*;
    use std::ffi::c_void;
    use windows_sys::Win32::Foundation::{CloseHandle, LocalFree, BOOL, HANDLE, HWND, LPARAM, RECT};
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    use windows_sys::Win32::System::Threading::{
        CreateMutexW, OpenProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
        NORMAL_PRIORITY_CLASS, PROCESS_SET_INFORMATION,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowThreadProcessId, IsWindowVisible, SetWindowPos,
        SetWindowTextW, ShowWindow, SystemParametersInfoW, GW_OWNER, SPI_GETWORKAREA,
        SWP_NOACTIVATE, SWP_NOZORDER, SW_RESTORE,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Holds the Roblox singleton objects for as long as it lives.
    pub struct MultiInstance {
        handles: Vec<isize>,
    }

    impl Drop for MultiInstance {
        fn drop(&mut self) {
            for h in &self.handles {
                unsafe { CloseHandle(*h as HANDLE) };
            }
        }
    }

    pub fn enable_multi_instance() -> Res<MultiInstance> {
        let mut handles = Vec::new();
        for name in SINGLETON_NAMES {
            let w = wide(name);
            let h = unsafe { CreateMutexW(std::ptr::null(), 1, w.as_ptr()) };
            if !h.is_null() {
                handles.push(h as isize);
            }
        }
        if handles.is_empty() {
            return fail("Couldn't enable multi-Roblox. Close every Roblox window and try again.");
        }
        Ok(MultiInstance { handles })
    }

    pub fn protect(data: &[u8], entropy: &[u8]) -> Res<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
            let ent = CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 };
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
            let ok = CryptProtectData(
                &input,
                std::ptr::null(),
                &ent,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 {
                return fail("Windows refused to protect the vault key.");
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as *mut c_void);
            Ok(v)
        }
    }

    pub fn unprotect(data: &[u8], entropy: &[u8]) -> Res<Vec<u8>> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
            let ent = CRYPT_INTEGER_BLOB { cbData: entropy.len() as u32, pbData: entropy.as_ptr() as *mut u8 };
            let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
            let ok = CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                &ent,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            );
            if ok == 0 {
                return fail("This data was protected by a different Windows user or PC and can't be opened here.");
            }
            let v = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
            LocalFree(out.pbData as *mut c_void);
            Ok(v)
        }
    }

    struct EnumCtx {
        pid: u32,
        out: Vec<isize>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam as *mut EnumCtx);
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == ctx.pid && IsWindowVisible(hwnd) != 0 && GetWindow(hwnd, GW_OWNER).is_null() {
            ctx.out.push(hwnd as isize);
        }
        1
    }

    fn windows_for_pid(pid: u32) -> Vec<isize> {
        let mut ctx = EnumCtx { pid, out: Vec::new() };
        unsafe { EnumWindows(Some(enum_cb), &mut ctx as *mut EnumCtx as LPARAM) };
        ctx.out
    }

    pub fn set_window_title(pid: u32, title: &str) -> bool {
        let w = wide(title);
        let wins = windows_for_pid(pid);
        for h in &wins {
            unsafe { SetWindowTextW(*h as HWND, w.as_ptr()) };
        }
        !wins.is_empty()
    }

    pub fn tile_windows(pids: &[u32]) -> Res<usize> {
        let hwnds: Vec<isize> = pids.iter().filter_map(|p| windows_for_pid(*p).first().copied()).collect();
        if hwnds.is_empty() {
            return fail("No Roblox windows found to arrange.");
        }
        let mut area = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut area as *mut RECT as *mut c_void, 0) };
        let n = hwnds.len() as i32;
        let cols = (n as f64).sqrt().ceil() as i32;
        let rows = (n + cols - 1) / cols;
        let w = (area.right - area.left) / cols;
        let h = (area.bottom - area.top) / rows;
        for (i, hwnd) in hwnds.iter().enumerate() {
            let i = i as i32;
            let x = area.left + (i % cols) * w;
            let y = area.top + (i / cols) * h;
            unsafe {
                ShowWindow(*hwnd as HWND, SW_RESTORE);
                SetWindowPos(*hwnd as HWND, std::ptr::null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
            }
        }
        Ok(hwnds.len())
    }

    pub fn set_low_priority(pid: u32, low: bool) {
        unsafe {
            let h = OpenProcess(PROCESS_SET_INFORMATION, 0, pid);
            if !h.is_null() {
                SetPriorityClass(h, if low { BELOW_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS });
                CloseHandle(h);
            }
        }
    }

    pub const OS_PROTECTION: bool = true;
}

#[cfg(not(any(windows, feature = "wincheck")))]
mod imp {
    use super::*;

    pub struct MultiInstance;

    pub fn enable_multi_instance() -> Res<MultiInstance> {
        Ok(MultiInstance)
    }
    pub fn protect(_data: &[u8], _entropy: &[u8]) -> Res<Vec<u8>> {
        fail("Windows account protection is only available on Windows.")
    }
    pub fn unprotect(_data: &[u8], _entropy: &[u8]) -> Res<Vec<u8>> {
        fail("Windows account protection is only available on Windows.")
    }
    pub fn set_window_title(_pid: u32, _title: &str) -> bool {
        false
    }
    pub fn tile_windows(_pids: &[u32]) -> Res<usize> {
        fail("Arranging windows is only supported on Windows.")
    }
    pub fn set_low_priority(_pid: u32, _low: bool) {}

    pub const OS_PROTECTION: bool = false;
}

pub use imp::*;
