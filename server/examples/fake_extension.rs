//! Stands in for a NIP-07 extension when testing without a browser: reads
//! a request body (what hext.js would hand the extension) on stdin and
//! prints the answer. The method is the first argument: `sign_event` (the
//! default), `nip44_encrypt`, `nip44_decrypt`, `nip04_decrypt` or a
//! `*_decrypt_batch`; `pubkey` prints the key. The key comes from SPIKE_KEY (a
//! throwaway hex secret), never a real account.
use std::io::Read;

use nostr::prelude::*;

fn main() {
    let keys = Keys::parse(&std::env::var("SPIKE_KEY").expect("SPIKE_KEY")).expect("key");
    if std::env::args().nth(1).as_deref() == Some("pubkey") {
        println!("{}", keys.public_key().to_hex());
        return;
    }
    let mut raw = String::new();
    std::io::stdin().read_to_string(&mut raw).unwrap();
    let t: serde_json::Value = serde_json::from_str(&raw).expect("json");
    let method = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sign_event".into());
    // A batch, answered as hext.js answers one: a result per item, in order.
    if let Some(single) = method.strip_suffix("_batch") {
        let results: Vec<serde_json::Value> = t["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| match decrypt(&keys, single, item) {
                Ok(v) => serde_json::json!({ "ok": true, "value": v }),
                Err(_) => serde_json::json!({ "ok": false }),
            })
            .collect();
        println!("{}", serde_json::json!({ "results": results }));
        return;
    }
    if method == "nip04_decrypt" {
        let answer = match decrypt(&keys, &method, &t) {
            Ok(r) => serde_json::json!({ "result": r }),
            Err(e) => serde_json::json!({ "error": e }),
        };
        println!("{answer}");
        return;
    }
    // NIP-44, answered as an extension's nip44.encrypt/decrypt would be.
    if method.starts_with("nip44_") {
        let peer = PublicKey::parse(t["pubkey"].as_str().unwrap()).expect("peer");
        let result = if method == "nip44_encrypt" {
            nip44::encrypt(
                keys.secret_key(),
                &peer,
                t["plaintext"].as_str().unwrap(),
                nip44::Version::V2,
            )
        } else {
            nip44::decrypt(keys.secret_key(), &peer, t["ciphertext"].as_str().unwrap())
        };
        let answer = match result {
            Ok(r) => serde_json::json!({ "result": r }),
            Err(e) => serde_json::json!({ "error": e.to_string() }),
        };
        println!("{answer}");
        return;
    }
    let tags: Vec<Tag> = t["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tag| {
            let parts: Vec<String> = tag
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_str().unwrap().to_owned())
                .collect();
            Tag::parse(parts).unwrap()
        })
        .collect();
    let unsigned = UnsignedEvent::new(
        keys.public_key(),
        Timestamp::from(t["created_at"].as_u64().unwrap()),
        Kind::from(t["kind"].as_u64().unwrap() as u16),
        tags,
        t["content"].as_str().unwrap().to_owned(),
    );
    println!("{}", keys.sign_event(unsigned).unwrap().as_json());
}

/// One decrypt, by `method` (`nip44_decrypt` or `nip04_decrypt`).
fn decrypt(keys: &Keys, method: &str, item: &serde_json::Value) -> Result<String, String> {
    let peer =
        PublicKey::parse(item["pubkey"].as_str().unwrap_or_default()).map_err(|e| e.to_string())?;
    let ct = item["ciphertext"].as_str().unwrap_or_default();
    match method {
        "nip44_decrypt" => nip44::decrypt(keys.secret_key(), &peer, ct).map_err(|e| e.to_string()),
        "nip04_decrypt" => nip04::decrypt(keys.secret_key(), &peer, ct).map_err(|e| e.to_string()),
        other => Err(format!("unknown method {other}")),
    }
}
