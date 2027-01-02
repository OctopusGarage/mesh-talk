//! Shared shape for LAN and public browser mailbox reads.

use mesh_talk_protocol::mailbox::browser::{browser_mail_page_allows, browser_mail_page_max_rows};

#[derive(Default)]
pub struct BrowserMailPage {
    pub items: Vec<BrowserMail>,
    pub more: bool,
    wire_bytes: u32,
}

pub struct BrowserMail {
    pub id: [u8; 32],
    pub cursor: i64,
    pub wire: Vec<u8>,
    pub expires_ms: u64,
}

impl BrowserMailPage {
    pub(crate) fn scan_limit() -> i64 {
        i64::from(browser_mail_page_max_rows()) + 1
    }

    pub(crate) fn append(
        &mut self,
        id: [u8; 32],
        cursor: i64,
        wire: Vec<u8>,
        expires_ms: u64,
    ) -> bool {
        let bytes = u32::try_from(wire.len()).unwrap_or(u32::MAX);
        if !browser_mail_page_allows(self.items.len() as u32, self.wire_bytes, bytes) {
            self.more = true;
            return false;
        }
        self.wire_bytes += bytes;
        self.items.push(BrowserMail {
            id,
            cursor,
            wire,
            expires_ms,
        });
        true
    }
}
