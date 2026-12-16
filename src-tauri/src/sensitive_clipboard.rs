//! Timed plain-text copies on macOS. Keep only the pasteboard ownership
//! count across the delay, never a second copy of the user's text.
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
use objc2_foundation::NSString;
use std::{sync::Mutex, time::Duration};

fn write(board: &NSPasteboard, text: &str) -> Result<isize, &'static str> {
    let value = NSString::from_str(text);
    let count = board.clearContents();
    // SAFETY: AppKit exports this immutable string constant on supported macOS.
    if !board.setString_forType(&value, unsafe { NSPasteboardTypeString }) {
        return Err("Clipboard write failed");
    }
    Ok(count)
}

fn expire(board: &NSPasteboard, count: isize) {
    if board.changeCount() == count {
        board.clearContents();
    }
}

#[tauri::command]
pub fn copy_expiring_text(
    handle: tauri::AppHandle,
    text: String,
    seconds: u32,
) -> Result<(), &'static str> {
    static TIMER: Mutex<Option<tauri::async_runtime::JoinHandle<()>>> = Mutex::new(None);
    if text.is_empty() || text.len() > 1024 * 1024 || !(1..=86400).contains(&seconds) {
        return Err("Invalid clipboard request");
    }
    let count = write(&NSPasteboard::generalPasteboard(), &text)?;
    let next = tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(seconds.into())).await;
        let _ =
            handle.run_on_main_thread(move || expire(&NSPasteboard::generalPasteboard(), count));
    });
    if let Some(previous) = TIMER
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(next)
    {
        previous.abort();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn identical_replacement_retains_ownership() {
        objc2::rc::autoreleasepool(|_| {
            // Never touch the user's system clipboard in tests.
            let board = NSPasteboard::pasteboardWithUniqueName();
            let first = write(&board, "same").unwrap();
            let second = write(&board, "same").unwrap();
            assert_ne!(first, second);
            expire(&board, first);
            assert_eq!(board.changeCount(), second);
            expire(&board, second);
            assert_ne!(board.changeCount(), second);
        });
    }
}
