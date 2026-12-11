//! What every request shares.

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use satori_core::manager::Core;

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
    /// A message for the next page, after an action that reloads it (one
    /// person uses the server, so one slot is enough).
    pub flash: Mutex<Option<Flash>>,
}

pub enum Flash {
    Ok(String),
    Error(String),
}

impl App {
    /// Show `flash` on the next page.
    pub fn flash(&self, flash: Flash) {
        *self.flash.lock().unwrap() = Some(flash);
    }
}

pub type Shared = Arc<App>;
