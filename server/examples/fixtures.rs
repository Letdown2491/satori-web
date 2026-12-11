//! A private relay in memory with test accounts in it, so pages can be
//! tried with real-looking data without touching public relays or real
//! accounts. Run the server on a network with no internet, beside this.
//!
//! - `fixtures serve <port> <ws-url>` runs the relay on `<port>` and loads
//!   Alice and Bob: profiles, 60 and 20 posts across a week, a long post,
//!   a mention, a link, a reply and a pinned post, plus the tester's relay
//!   list. `<ws-url>` is how the server reaches the relay.
//! - `fixtures store <ws-url>` saves the tester's relay list into the
//!   store at `$XDG_DATA_HOME/satori`, while the server is stopped, so
//!   the core reads from and publishes to that relay.
//!
//! The tester's key comes from SPIKE_KEY (a throwaway hex secret). Alice's
//! and Bob's keys are made from fixed words, so they're the same each run.
use nostr_sdk::prelude::*;

fn person(seed: &str) -> Keys {
    use sha2::{Digest, Sha256};
    let secret = Sha256::digest(seed.as_bytes());
    Keys::new(SecretKey::from_slice(&secret).expect("key"))
}

fn sign(keys: &Keys, kind: Kind, content: &str, tags: Vec<Tag>, at: u64) -> Event {
    keys.sign_event(UnsignedEvent::new(
        keys.public_key(),
        Timestamp::from(at),
        kind,
        tags,
        content,
    ))
    .expect("sign")
}

fn relay_list(tester: &Keys, relay: &str, at: u64) -> Event {
    sign(
        tester,
        Kind::RelayList,
        "",
        vec![Tag::parse(["r", relay]).unwrap()],
        at,
    )
}

fn events(tester: &Keys, relay: &str) -> Vec<Event> {
    let now = Timestamp::now().as_secs();
    let (alice, bob) = (
        person("satori-web test alice"),
        person("satori-web test bob"),
    );
    let mut out = vec![
        relay_list(tester, relay, now - 7200),
        sign(
            &alice,
            Kind::Metadata,
            r#"{"name":"Alice","about":"Test account for Satori's local relay. Writes about tea and trains.","nip05":""}"#,
            vec![],
            now - 9 * 86400,
        ),
        sign(
            &bob,
            Kind::Metadata,
            r#"{"name":"Bob","about":"Another test account."}"#,
            vec![],
            now - 9 * 86400,
        ),
    ];
    for k in [&alice, &bob] {
        out.push(relay_list(k, relay, now - 9 * 86400));
    }
    // Alice: 60 posts, one every 3 hours back over 7.5 days, so Home pages.
    let mut first = None;
    for i in 0..60u64 {
        let text = match i {
            5 => format!(
                "Tea notes, day {i}.\n\n{}",
                "A long post about steeping times. ".repeat(40)
            ),
            9 => format!(
                "Talking trains with nostr:{} today.",
                bob.public_key().to_bech32().unwrap()
            ),
            12 => {
                "A link: https://example.com/trains/timetables, and the end of the sentence.".into()
            }
            _ => format!("Alice's post number {}.", 60 - i),
        };
        let ev = sign(
            &alice,
            Kind::TextNote,
            &text,
            vec![],
            now - 600 - i * 3 * 3600,
        );
        if i == 2 {
            first = Some(ev.clone());
        }
        out.push(ev);
    }
    let pinned = first.expect("post");
    // Bob: 20 posts, and a reply to Alice's third post.
    for i in 0..20u64 {
        out.push(sign(
            &bob,
            Kind::TextNote,
            &format!("Bob's post number {}.", 20 - i),
            vec![],
            now - 1200 - i * 7 * 3600,
        ));
    }
    out.push(sign(
        &bob,
        Kind::TextNote,
        "Agreed, the 7:40 is always late.",
        vec![
            Tag::parse(["e", &pinned.id.to_hex(), relay, "root"]).unwrap(),
            Tag::public_key(alice.public_key()),
        ],
        now - 300,
    ));
    // Alice pins her third post (NIP-51 kind 10001).
    out.push(sign(
        &alice,
        Kind::PinList,
        "",
        vec![Tag::event(pinned.id)],
        now - 200,
    ));
    out
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let tester = || Keys::parse(&std::env::var("SPIKE_KEY").expect("SPIKE_KEY")).expect("key");
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [_, "serve", port, url] => {
            let relay = LocalRelay::builder()
                .addr("0.0.0.0".parse().unwrap())
                .port(port.parse().expect("port"))
                .build();
            relay.run().await.expect("relay");
            let events = events(&tester(), url);
            let n = events.len();
            for ev in events {
                relay.add_event(ev).await.expect("add");
            }
            println!("relay on port {port} with {n} events, reached as {url}");
            tokio::signal::ctrl_c().await.ok();
        }
        [_, "store", url] => {
            let store = satori_core::store::Store::open().await.expect("store");
            store
                .save(&relay_list(
                    &tester(),
                    url,
                    Timestamp::now().as_secs() - 7200,
                ))
                .await
                .expect("save");
            println!("saved the tester's relay list ({url}) to the store");
        }
        [_, "people"] => {
            for who in ["alice", "bob"] {
                let pk = person(&format!("satori-web test {who}")).public_key();
                println!("{who} {}", pk.to_bech32().unwrap());
            }
        }
        _ => panic!(
            "usage: fixtures serve <port> <ws-url> | fixtures store <ws-url> | fixtures people"
        ),
    }
}
