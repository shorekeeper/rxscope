//! Text exchange with the system clipboard.
//! The clipboard is opened for the duration of one call and closed again, so it is never held across frames. Another process holding it at that moment makes the call fail; nothing is retried, because the operator can repeat the gesture and a blocked frame cannot be taken back.

use super::ffi::*;

/// Longest text read from the clipboard, in UTF-16 units. Bounds the scan for the terminator in a block whose reported size cannot be trusted further.
const MAX_UNITS: usize = 16 * 1024 * 1024;

/// Handle for clipboard access on behalf of one window.
/// The window is the clipboard owner while text is being stored; the system refuses to store data for an owner of null. The handle holds no resource and stays valid to keep after the window is gone: every call then fails.
#[derive(Debug, Clone, Copy)]
pub struct Clipboard {
    hwnd: HWND,
}

impl Clipboard {
    pub(super) fn new(hwnd: HWND) -> Clipboard {
        Clipboard { hwnd }
    }

    /// Text on the clipboard, or `None` when it holds none or cannot be opened. Line breaks arrive as the source wrote them.
    pub fn text(&self) -> Option<String> {
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return None;
            }
            let text = read_text();
            CloseClipboard();
            text
        }
    }

    /// Replaces the clipboard content with a text. Returns false when the clipboard could not be opened or the text could not be stored. A NUL inside the text ends it for every reader.
    pub fn set_text(&self, text: &str) -> bool {
        let units = super::wide(text);
        unsafe {
            if OpenClipboard(self.hwnd) == 0 {
                return false;
            }
            let stored = EmptyClipboard() != 0 && write_text(&units);
            CloseClipboard();
            stored
        }
    }
}

/// Reads the text block of an open clipboard. The block belongs to the clipboard and is only locked for the copy.
unsafe fn read_text() -> Option<String> {
    let memory = GetClipboardData(CF_UNICODETEXT);
    if memory.is_null() {
        return None;
    }
    let data = GlobalLock(memory) as *const u16;
    if data.is_null() {
        return None;
    }

    let capacity = (GlobalSize(memory) / 2).min(MAX_UNITS);
    let units = std::slice::from_raw_parts(data, capacity);
    let length = units.iter().position(|&unit| unit == 0).unwrap_or(capacity);
    let text = String::from_utf16_lossy(&units[..length]);
    GlobalUnlock(memory);
    Some(text)
}

/// Stores terminated UTF-16 text on an open, emptied clipboard. The block is owned by the system once it has been accepted and is freed here otherwise.
unsafe fn write_text(units: &[u16]) -> bool {
    let memory = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(units));
    if memory.is_null() {
        return false;
    }
    let target = GlobalLock(memory) as *mut u16;
    if target.is_null() {
        GlobalFree(memory);
        return false;
    }
    std::ptr::copy_nonoverlapping(units.as_ptr(), target, units.len());
    GlobalUnlock(memory);

    if SetClipboardData(CF_UNICODETEXT, memory).is_null() {
        GlobalFree(memory);
        return false;
    }
    true
}