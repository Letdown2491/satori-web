//! What every request shares.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use satori_core::manager::{Core, PublishRx};

use crate::auth::{Owner, Sessions};
use crate::signer::Hub;

pub struct App {
    pub core: Arc<Core>,
    pub owner: Arc<Owner>,
    pub sessions: Sessions,
    pub signer: Hub,
    /// The first home feed arms the core's background work, as desktop's
    /// first feed does; later loads refresh.
    pub bootstrapped: AtomicBool,
    /// The new posts pill's "Hide until Satori restarts" (design.md, New
    /// posts): this run of the server only.
    pub new_posts_paused: AtomicBool,
    /// A message for the next page, after an action that reloads it (one
    /// person uses the server, so one slot is enough).
    pub flash: Mutex<Option<Flash>>,
    /// Posts in their undo window, by the core's token: each channel says
    /// how its post ends, for the status line and for Undo.
    pub held: Mutex<HashMap<u64, Held>>,
    /// Reposts in their undo window, by the post they repost: the post
    /// reads as reposted, and Undo repost cancels the hold.
    pub held_reposts: Mutex<HashMap<nostr::prelude::EventId, u64>>,
    /// Something on Notifications you haven't seen: the nav's dot.
    pub notif_unread: AtomicBool,
    /// Checks Notifications for the dot now, not at its next turn.
    pub notif_check: tokio::sync::Notify,
    /// Your last visit to Notifications before this one (Unix seconds):
    /// what came after it is New.
    pub notif_seen_before: AtomicU64,
    /// Feed pages whose relays are still answering.
    pub readings: Mutex<crate::pages::gaps::Readings>,
    /// The rest of a notifications answer, for the page that shows its start.
    pub notif_pending: Mutex<crate::pages::notifications::Pending>,
    /// The posts the notifications shown last are about.
    pub notif_parents: Mutex<HashMap<String, satori_core::manager::ParentNote>>,
    /// The videos playing, each through the core's range proxy.
    pub videos: crate::media::Videos,
    /// Files attached to posts being written, by the compose form's key.
    pub attachments: Mutex<HashMap<String, Vec<crate::pages::compose::Attachment>>>,
    /// Each composer's last GIF search, by its key (#36).
    pub gif_results: Mutex<HashMap<String, Vec<satori_core::gifs::Gif>>>,
    /// The column just added or asked for again, washed and scrolled to
    /// on the next Home (D163). Taken once.
    pub fresh_column: Mutex<Option<usize>>,
    /// What a post in its undo window was, by its hold token: Undo puts
    /// it back in Drafts.
    pub held_drafts: Mutex<HashMap<u64, satori_core::nip::nip37::Form>>,
    /// The Drafts page's sync and decrypt is still running.
    pub drafts_syncing: Arc<AtomicBool>,
    /// A wallet connection waiting on "Allow & retry", and the last
    /// connect error.
    pub wallet_pending: Mutex<crate::pages::wallet::Pending>,
    /// What the Scruple wallet is busy with.
    pub scruple_work: Mutex<crate::pages::scruple::Work>,
    /// The codes of the zap sheet and the wallet's Send, each good for one
    /// payment.
    pub zap_codes: Mutex<crate::pages::zap::Codes>,
}

pub struct Held {
    pub rx: PublishRx,
    /// When the core sends it if nobody undoes it.
    pub sends_at: Instant,
}

pub enum Flash {
    Ok(String),
    Error(String),
}

impl App {
    /// Signed out: drop what was read, and start the core's background work
    /// again with the next feed.
    pub fn forget_reads(&self) {
        self.bootstrapped.store(false, Ordering::SeqCst);
        self.notif_unread.store(false, Ordering::SeqCst);
        self.notif_seen_before.store(0, Ordering::SeqCst);
        self.readings.lock().unwrap().clear();
        *self.notif_pending.lock().unwrap() = None;
        self.notif_parents.lock().unwrap().clear();
    }

    /// Signed in, perhaps on a second device: the core has a new session,
    /// which needs its background work. The dot says what came meanwhile.
    pub fn signed_in(&self) {
        self.bootstrapped.store(false, Ordering::SeqCst);
        self.notif_check.notify_one();
    }

    /// Show `flash` on the next page.
    pub fn flash(&self, flash: Flash) {
        *self.flash.lock().unwrap() = Some(flash);
    }
}

pub type Shared = Arc<App>;
