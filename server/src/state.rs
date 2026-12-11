//! What every request shares.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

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
}

pub type Shared = Arc<App>;
