//! Stands in for a NIP-07 extension when testing without a browser: reads
//! a request body (what hext.js would hand the extension) on stdin and
//! prints the answer. The method is the first argument: `sign_event` (the
//! default), `nip44_encrypt` or `nip44_decrypt`; `pubkey` prints the key. The key comes from SPIKE_KEY (a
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
    // NIP-44, answered as an extension's nip44.encrypt/decrypt would be.
    let method = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "sign_event".into());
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
