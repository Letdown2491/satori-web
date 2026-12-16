//! The core's own preferences (`prefs.json` in the data folder), the file
//! Satori for desktop writes and satori-core reads: content kinds, spam
//! signals, the trust switches, the undo window, the feed history window.
//! The web's own choices (theme, zap presets, the new posts button) stay
//! in `web-prefs.json` (settings.rs).
//!
//! Keys the apps sync over NIP-78 are stamped with the time of the change
//! (`{key}_at`) and published, as desktop does, so a slot from before the
//! change never wins at the next sign-in.

use std::sync::Arc;

use satori_core::config;
use satori_core::manager::Core;
use serde_json::Value;

fn path() -> std::path::PathBuf {
    config::state_file(config::files::PREFS)
}

/// The whole file, or an empty object.
pub fn read() -> Value {
    std::fs::read_to_string(path())
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Default::default()))
}

/// A switch, or `default` when it was never set.
pub fn get_bool(key: &str, default: bool) -> bool {
    read().get(key).and_then(Value::as_bool).unwrap_or(default)
}

/// Write `key`, and its time stamp when the apps sync it. Then publish
/// it when it syncs. Atomic, so a crash never leaves a cut-off file.
pub fn set(core: &Arc<Core>, key: &str, value: Value) -> std::io::Result<()> {
    let mut all = read();
    let synced = satori_core::nip::nip78::synced_key(key);
    if let Some(obj) = all.as_object_mut() {
        obj.insert(key.into(), value.clone());
        if synced {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            obj.insert(format!("{key}_at"), now.into());
        }
    }
    let body = serde_json::to_vec_pretty(&all).map_err(std::io::Error::other)?;
    satori_core::sidecar::try_write_atomic(&path(), &body)?;
    if synced {
        // Signed in the background; the toggle doesn't wait on the signer.
        let _ = core.publish_app_data(key, value);
    }
    Ok(())
}

/// The content kinds hidden from the feed (`content_hidden`).
pub fn hidden_kinds() -> Vec<u16> {
    read()
        .get("content_hidden")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .unwrap_or_default()
}

/// Hide or show `kinds` in the feed.
pub fn set_kinds_hidden(core: &Arc<Core>, kinds: &[u16], hidden: bool) -> std::io::Result<()> {
    let mut list = hidden_kinds();
    list.retain(|k| !kinds.contains(k));
    if hidden {
        list.extend_from_slice(kinds);
    }
    list.sort_unstable();
    set(core, "content_hidden", serde_json::json!(list))
}

/// How many days of feed history the store keeps, if limited.
pub fn retention_days() -> Option<u64> {
    retention_of(read().get("retention_days"))
}

/// How the core reads `retention_days` (store.rs): unset is 90 days,
/// "forever" is no window, and a number is clamped to 7 days to 10 years.
fn retention_of(v: Option<&Value>) -> Option<u64> {
    match v {
        Some(Value::String(s)) if s == "forever" => None,
        Some(v) => Some(v.as_u64().map(|d| d.clamp(7, 3650)).unwrap_or(90)),
        None => Some(90),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn retention_reads_as_the_core_reads_it() {
        use serde_json::json;
        assert_eq!(super::retention_of(None), Some(90));
        assert_eq!(super::retention_of(Some(&json!("forever"))), None);
        assert_eq!(super::retention_of(Some(&json!(30))), Some(30));
        assert_eq!(super::retention_of(Some(&json!(1))), Some(7));
        assert_eq!(super::retention_of(Some(&json!("soon"))), Some(90));
    }

    #[test]
    fn the_synced_keys_are_the_cores() {
        // The web stamps exactly the keys the core syncs.
        assert!(satori_core::nip::nip78::synced_key("content_hidden"));
        assert!(satori_core::nip::nip78::synced_key("spam_signals"));
        assert!(!satori_core::nip::nip78::synced_key("thread_collapse"));
    }
}
