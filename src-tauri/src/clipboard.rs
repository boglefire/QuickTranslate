//! Read the clipboard right after the user's second Ctrl+C.

use std::time::{Duration, Instant};

pub enum Captured {
    Text(String),
    Image(crate::capture::Rgba),
    Empty,
}

#[cfg(windows)]
fn sequence() -> u32 {
    unsafe { windows::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

#[cfg(not(windows))]
fn sequence() -> u32 {
    0
}

/// Wait briefly for the target app to finish its copy, then read the clipboard.
pub fn capture_after_copy(settle: Duration) -> Captured {
    let start_seq = sequence();
    let started = Instant::now();
    while sequence() == start_seq && started.elapsed() < settle {
        std::thread::sleep(Duration::from_millis(5));
    }
    for attempt in 0..6 {
        match arboard::Clipboard::new() {
            Ok(mut clipboard) => {
                if let Ok(text) = clipboard.get_text() {
                    let text = text.trim();
                    if !text.is_empty() {
                        return Captured::Text(text.to_string());
                    }
                }
                if let Ok(image) = clipboard.get_image() {
                    return Captured::Image(crate::capture::Rgba {
                        width: image.width as u32,
                        height: image.height as u32,
                        pixels: image.bytes.into_owned(),
                    });
                }
                return Captured::Empty;
            }
            Err(_) => std::thread::sleep(Duration::from_millis(10 * (attempt + 1))),
        }
    }
    Captured::Empty
}
