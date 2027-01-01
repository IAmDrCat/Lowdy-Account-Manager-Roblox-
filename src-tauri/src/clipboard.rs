//! Puts a password on the Windows clipboard for a moment.

/// A copied password. Dropping this clears it, unless something else has been
/// copied since.
pub struct Copied(u32);

impl Drop for Copied {
    fn drop(&mut self) {
        imp::clear(self.0);
    }
}

/// Copy a password, kept out of clipboard history (Win+V) and off other PCs.
/// `hwnd` is the window that owns it. Returns `None` if that failed.
pub fn copy_secret(hwnd: isize, text: &str) -> Option<Copied> {
    imp::copy(hwnd, text).map(Copied)
}

#[cfg(any(windows, feature = "wincheck"))]
mod imp {
    use std::ffi::c_void;
    use std::ptr::null_mut;
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::*;
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Opens the clipboard, and closes it when dropped.
    struct Open;

    impl Open {
        fn new(hwnd: isize) -> Option<Self> {
            // Another app may have it open for a moment.
            for _ in 0..10 {
                if unsafe { OpenClipboard(hwnd as *mut c_void) } != 0 {
                    return Some(Open);
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            None
        }
    }

    impl Drop for Open {
        fn drop(&mut self) {
            unsafe { CloseClipboard() };
        }
    }

    /// The clipboard must be open.
    unsafe fn put(format: u32, data: &[u16]) -> bool {
        let mem = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(data));
        if mem.is_null() {
            return false;
        }
        let p = GlobalLock(mem) as *mut u16;
        if p.is_null() {
            GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        GlobalUnlock(mem);
        // Windows owns the memory once this works.
        if format == 0 || SetClipboardData(format, mem) == null_mut() {
            GlobalFree(mem);
            return false;
        }
        true
    }

    /// Returns the clipboard's sequence number, which changes with every copy.
    pub fn copy(hwnd: isize, text: &str) -> Option<u32> {
        let open = Open::new(hwnd)?;
        unsafe {
            EmptyClipboard();
            // Say it's private first. A zero DWORD means "no" to the last two.
            for name in ["ExcludeClipboardContentFromMonitorProcessing", "CanIncludeInClipboardHistory", "CanUploadToCloudClipboard"] {
                if !put(RegisterClipboardFormatW(wide(name).as_ptr()), &[0, 0]) {
                    return None;
                }
            }
            if !put(CF_UNICODETEXT, &wide(text)) {
                return None;
            }
            drop(open);
            Some(GetClipboardSequenceNumber())
        }
    }

    pub fn clear(copied: u32) {
        let Some(_open) = Open::new(0) else { return };
        unsafe {
            if GetClipboardSequenceNumber() == copied {
                EmptyClipboard();
            }
        }
    }
}

#[cfg(not(any(windows, feature = "wincheck")))]
mod imp {
    pub fn copy(_: isize, _: &str) -> Option<u32> {
        None
    }
    pub fn clear(_: u32) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows_sys::Win32::System::DataExchange::{CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard};
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    fn read() -> Option<String> {
        unsafe {
            assert_ne!(OpenClipboard(std::ptr::null_mut()), 0);
            let mem = if IsClipboardFormatAvailable(13) != 0 { GetClipboardData(13) } else { std::ptr::null_mut() };
            let text = (!mem.is_null()).then(|| {
                let p = GlobalLock(mem) as *const u16;
                let len = (0..).take_while(|i| *p.add(*i) != 0).count();
                let s = String::from_utf16(std::slice::from_raw_parts(p, len)).unwrap();
                GlobalUnlock(mem);
                s
            });
            CloseClipboard();
            text
        }
    }

    #[test]
    fn clears_its_own_copy_and_nothing_else() {
        let first = copy_secret(0, "hunter2 é").expect("copied");
        assert_eq!(read().as_deref(), Some("hunter2 é"));
        let second = copy_secret(0, "newer").expect("copied");
        drop(first);
        assert_eq!(read().as_deref(), Some("newer"));
        drop(second);
        assert_eq!(read(), None);
    }
}
