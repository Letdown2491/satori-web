//! A private relay in memory with test accounts in it, so pages can be
//! tried with real-looking data without touching public relays or real
//! accounts. Run the server on a network with no internet, beside this.
//!
//! - `fixtures serve <port> <ws-url> [missed]` runs the relay on `<port>` and loads
//!   Alice and Bob: profiles, 60 and 20 posts across a week, a long post,
//!   a mention, a link, a reply, a pinned post, a poll, an event, an
//!   article and a quote, attestations of each shape seen on relays
//!   (#40), plus the tester's relay list and follows (Alice and Bob).
//!   `<ws-url>` is how the server reaches the relay. `[missed]` adds that
//!   many posts by Alice, twenty a second, for a busy time offline.
//! - `fixtures store <ws-url>` saves the tester's relay list into the
//!   store at `$XDG_DATA_HOME/satori`, while the server is stopped, so
//!   the core reads from and publishes to that relay.
//!
//! - `fixtures notify <ws-url> <note-hex>` has Alice and Bob answer the
//!   tester's note on the running relay: a reply, a reaction, a repost
//!   and a mention, for the notifications page.
//! - `fixtures post <ws-url> <seconds-ago> <words>` has Alice post, dated
//!   that long ago: for posts the server missed while the relay was away.
//! - `fixtures wallet <ws-url> [quiet|empty|silent]` runs a pretend Nostr
//!   Wallet Connect wallet on the relay and prints its connection string.
//!   It answers get_info and get_balance, and "pays" any invoice with a
//!   made-up preimage. `quiet` keeps its balance to itself, `empty` has no
//!   money left, and `silent` never says whether it paid. No money is
//!   involved.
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
            r#"{"name":"Alice","about":"Test account for Satori's local relay. Writes about tea and trains.","nip05":"","lud16":"alice@example.com"}"#,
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
    // A card of each kind that takes an answer (#15): a poll, an event
    // and an article, then a note quoting the pinned post.
    let t = |v: &[&str]| Tag::parse(v.iter().copied()).unwrap();
    out.push(sign(
        &alice,
        Kind::from(1068),
        "Which tea for the 7:40?",
        vec![
            t(&["option", "g", "Green"]),
            t(&["option", "b", "Black"]),
            t(&["option", "o", "Oolong"]),
            t(&["polltype", "singlechoice"]),
            t(&["relay", relay]),
            t(&["endsAt", &(now + 3 * 86400).to_string()]),
        ],
        now - 150,
    ));
    out.push(sign(
        &alice,
        Kind::from(31923),
        "Bring a flask. We meet under the departures board.",
        vec![
            t(&["d", "tea-on-the-740"]),
            t(&["title", "Tea on the 7:40"]),
            t(&["start", &(now + 2 * 86400).to_string()]),
            t(&["end", &(now + 2 * 86400 + 5400).to_string()]),
            t(&["location", "Platform 4"]),
        ],
        now - 140,
    ));
    out.push(sign(
        &alice,
        Kind::LongFormTextNote,
        "Steeping is mostly **patience**.\n\n## Water\n\nJust off the boil for black tea, cooler for green. See https://example.com/tea.\n\n![A white teapot](https://example.com/wide.png)\n\n- Green: 80 C, 2 minutes\n- Black: 95 C, 4 minutes\n\n> Tea is a habit, not a hobby.\n\n<script>alert('not run')</script>\n\n```\nsteep(minutes = 4)\n```",
        vec![
            t(&["d", "steeping"]),
            t(&["title", "A short guide to steeping"]),
            t(&["summary", "Water, time and patience."]),
            t(&["published_at", &(now - 130).to_string()]),
            t(&["t", "tea"]),
        ],
        now - 130,
    ));
    out.push(sign(
        &alice,
        Kind::TextNote,
        &format!(
            "Still true. nostr:{}",
            Nip19Event::new(pinned.id).to_bech32().unwrap()
        ),
        vec![Tag::parse(["q", &pinned.id.to_hex()]).unwrap()],
        now - 120,
    ));
    // The tester's people lists (NIP-51 kind 30000): one public, one with
    // its members encrypted to the tester (#16).
    out.push(sign(
        tester,
        Kind::from(30000),
        "",
        vec![
            t(&["d", "tea"]),
            t(&["title", "Tea people"]),
            Tag::public_key(alice.public_key()),
            Tag::public_key(bob.public_key()),
        ],
        now - 110,
    ));
    let hidden = serde_json::json!([["p", bob.public_key().to_hex()]]).to_string();
    let sealed = nip44::encrypt(
        tester.secret_key(),
        &tester.public_key(),
        hidden,
        nip44::Version::default(),
    )
    .expect("encrypt");
    out.push(sign(
        tester,
        Kind::from(30000),
        &sealed,
        vec![
            t(&["d", "quiet"]),
            t(&["title", "Quiet ones"]),
            Tag::public_key(alice.public_key()),
        ],
        now - 100,
    ));
    // Attestations (#40), one of each shape seen on public relays: Bob
    // vouches for Alice's pinned post (Attestr: d, e, s and a validity
    // window), Carol, whom the tester doesn't follow, disputes it
    // (WalletScrutiny's `validity`), Bob vouches for Alice herself
    // (Brainstorm: a lone p, `vouched`), and Alice is still checking one
    // of Bob's posts. The tester follows Alice and Bob, so the trust
    // chips have something to say.
    let carol = person("satori-web test carol");
    out.push(sign(
        &carol,
        Kind::Metadata,
        r#"{"name":"Carol","about":"A stranger to the tester.","lud16":"carol@example.com"}"#,
        vec![],
        now - 9 * 86400,
    ));
    out.push(sign(
        tester,
        Kind::ContactList,
        "",
        vec![
            Tag::public_key(alice.public_key()),
            Tag::public_key(bob.public_key()),
        ],
        now - 7000,
    ));
    let pin_hex = pinned.id.to_hex();
    out.push(sign(
        &bob,
        Kind::from(31871),
        "Checked with Alice on a call: this post is hers.",
        vec![
            t(&["d", "alice-pinned"]),
            t(&["e", &pin_hex, relay]),
            t(&["s", "valid"]),
            t(&["valid_from", &(now - 86400).to_string()]),
            t(&["valid_to", &(now + 180 * 86400).to_string()]),
        ],
        now - 90,
    ));
    out.push(sign(
        &carol,
        Kind::from(31871),
        "",
        vec![
            t(&["d", "alice-pinned"]),
            t(&["e", &pin_hex]),
            t(&["validity", "invalid"]),
        ],
        now - 80,
    ));
    out.push(sign(
        &bob,
        Kind::from(31871),
        "Known her for years.",
        vec![
            t(&["d", &alice.public_key().to_hex()]),
            t(&["p", &alice.public_key().to_hex(), relay]),
            t(&["s", "vouched"]),
        ],
        now - 70,
    ));
    let bobs_newest = out
        .iter()
        .filter(|e| e.pubkey == bob.public_key() && e.kind == Kind::TextNote)
        .max_by_key(|e| e.created_at)
        .map(|e| e.id.to_hex())
        .expect("bob's post");
    out.push(sign(
        &alice,
        Kind::from(31871),
        "Asking Bob where this number came from.",
        vec![
            t(&["d", "bob-newest"]),
            t(&["e", &bobs_newest]),
            t(&["s", "verifying"]),
        ],
        now - 60,
    ));
    // Ways to be paid (#55): Alice takes Lightning and other ways, Carol
    // Lightning only, Bob other ways only, Dave nothing. Then a post that
    // splits its zaps between Alice and Carol, and one that includes Bob,
    // who can't take his share.
    let targets = |who: &Keys, list: &[[&str; 2]]| {
        let tags = list.iter().map(|[k, a]| t(&["payto", k, a])).collect();
        sign(who, Kind::from(10133), "", tags, now - 9 * 86400)
    };
    out.push(targets(
        &alice,
        &[
            ["bitcoin", "bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4"],
            ["monero", "44AFFq5kSiGBoZ4NMDwYtN18obc8AemS33DBLWs3H7otXft3XjrpDtQGv7SqSsaBYBb98uNbr2VBBEt7f2wfn3RVGQBEP3A"],
            ["scruple", "xsl1pqqqsyqcyq5rqwzqfpg9scrgwpugpzysnzs23v9ccrydpk8qarc0saglnse"],
            ["cashme", "$alice"],
        ],
    ));
    out.push(targets(&bob, &[["venmo", "bob"]]));
    let dave = person("satori-web test dave");
    out.push(sign(
        &dave,
        Kind::Metadata,
        r#"{"name":"Dave","about":"Takes no money."}"#,
        vec![],
        now - 9 * 86400,
    ));
    for (text, second) in [
        ("Split between Alice and Carol.", &carol),
        ("Split between Alice and Bob.", &bob),
    ] {
        out.push(sign(
            &alice,
            Kind::TextNote,
            text,
            vec![
                t(&["zap", &alice.public_key().to_hex(), relay, "1"]),
                t(&["zap", &second.public_key().to_hex(), relay, "1"]),
            ],
            now - 50,
        ));
    }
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

/// A pretend NWC wallet: no info event, so clients use NIP-04, as
/// NIP-47 says for wallets that don't announce their encryption.
async fn wallet(url: &str, mode: &str) {
    let service = person("satori-web test wallet");
    let secret = person("satori-web test wallet connection");
    println!(
        "nostr+walletconnect://{}?relay={}&secret={}",
        service.public_key().to_hex(),
        url,
        secret.secret_key().to_secret_hex()
    );
    let client = Client::default();
    client.add_relay(url).await.expect("relay");
    client.connect().await;
    let filter = Filter::new()
        .kind(Kind::WalletConnectRequest)
        .pubkey(service.public_key())
        .since(Timestamp::now());
    client.subscribe(filter).await.expect("subscribe");
    let mut balance: u64 = 125_000_000;
    let mut notifications = client.notifications();
    while let Some(n) = notifications.next().await {
        let ClientNotification::Event { event, .. } = n else {
            continue;
        };
        let Ok(plain) = nip04::decrypt(service.secret_key(), &event.pubkey, &event.content) else {
            println!("couldn't read a request");
            continue;
        };
        let req: serde_json::Value = serde_json::from_str(&plain).unwrap_or_default();
        let method = req["method"].as_str().unwrap_or_default().to_string();
        println!("request: {method}");
        let result = match method.as_str() {
            "get_info" => serde_json::json!({
                "alias": "Test wallet",
                "network": "regtest",
                "methods": ["get_info", "get_balance", "pay_invoice"],
            }),
            "pay_invoice" if mode == "silent" => continue,
            "get_balance" if mode != "quiet" => {
                let left = if mode == "empty" { 5_000 } else { balance };
                serde_json::json!({ "balance": left })
            }
            "pay_invoice" if mode != "empty" => {
                balance = balance.saturating_sub(21_000);
                serde_json::json!({ "preimage": "00".repeat(32) })
            }
            _ => serde_json::Value::Null,
        };
        let body = if method == "pay_invoice" && result.is_null() {
            serde_json::json!({ "result_type": method, "error": { "code": "INSUFFICIENT_BALANCE", "message": "not enough" } })
        } else if result.is_null() {
            serde_json::json!({ "result_type": method, "error": { "code": "NOT_IMPLEMENTED", "message": "not in this test wallet" } })
        } else {
            serde_json::json!({ "result_type": method, "result": result })
        };
        let content =
            nip04::encrypt(service.secret_key(), &event.pubkey, body.to_string()).expect("encrypt");
        let answer = sign(
            &service,
            Kind::WalletConnectResponse,
            &content,
            vec![Tag::public_key(event.pubkey), Tag::event(event.id)],
            Timestamp::now().as_secs(),
        );
        client.send_event(&answer).await.expect("send");
    }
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
        [_, "serve", port, url, rest @ ..] => {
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
            // More than one load brings, for a server that was offline.
            let missed = rest.first().map_or(0, |n| n.parse().expect("count"));
            let (alice, now) = (person("satori-web test alice"), Timestamp::now().as_secs());
            for i in 1..=missed {
                let words = format!("Long night {i}");
                let ev = sign(&alice, Kind::TextNote, &words, vec![], now - i / 20);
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
        [_, "notify", url, note] => {
            let tester = tester().public_key();
            let note = EventId::parse(note).expect("note id");
            let alice = person("satori-web test alice");
            let bob = person("satori-web test bob");
            let now = Timestamp::now().as_secs();
            let to_note = || vec![Tag::event(note), Tag::public_key(tester)];
            let mut reply = to_note();
            reply[0] = Tag::parse(["e", &note.to_hex(), "", "root"]).unwrap();
            let events = [
                sign(
                    &alice,
                    Kind::TextNote,
                    "Glad you're testing this.",
                    reply,
                    now - 30,
                ),
                sign(&bob, Kind::Reaction, "🚀", to_note(), now - 20),
                sign(&bob, Kind::Repost, "", to_note(), now - 10),
                sign(
                    &alice,
                    Kind::TextNote,
                    &format!("Say hello to nostr:{}", tester.to_bech32().unwrap()),
                    vec![Tag::public_key(tester)],
                    now,
                ),
            ];
            let client = Client::default();
            client.add_relay(*url).await.expect("relay");
            client.connect().await;
            for ev in &events {
                client.send_event(ev).await.expect("send");
            }
            println!("sent {} notifications", events.len());
        }
        [_, "media", url] => {
            // Pictures for the media pass (#23): a tall one with its size
            // and a description, a pair, and one that fits. The files
            // don't exist; a browser test answers for them.
            let alice = person("satori-web test alice");
            let now = Timestamp::now().as_secs();
            let imeta = |file: &str, dim: &str, alt: &str| {
                let mut t = vec![
                    "imeta".to_string(),
                    format!("url https://example.com/{file}"),
                    "m image/png".to_string(),
                    format!("dim {dim}"),
                ];
                if !alt.is_empty() {
                    t.push(format!("alt {alt}"));
                }
                Tag::parse(t).unwrap()
            };
            let events = [
                sign(
                    &alice,
                    Kind::TextNote,
                    "The whole timetable board at the station. https://example.com/tall.png",
                    vec![imeta(
                        "tall.png",
                        "1000x2500",
                        "A departures board listing twenty trains, the 7:40 marked late.",
                    )],
                    now - 20,
                ),
                sign(
                    &alice,
                    Kind::TextNote,
                    "Two teapots. https://example.com/wide.png https://example.com/square.png",
                    vec![
                        imeta("wide.png", "1600x900", "A white teapot on a wooden table."),
                        imeta("square.png", "1000x1000", ""),
                    ],
                    now - 10,
                ),
                sign(
                    &alice,
                    Kind::TextNote,
                    "Morning light. https://example.com/fits.png",
                    vec![imeta("fits.png", "1200x1000", "")],
                    now,
                ),
            ];
            let client = Client::default();
            client.add_relay(*url).await.expect("relay");
            client.connect().await;
            for ev in &events {
                client.send_event(ev).await.expect("send");
            }
            println!("sent {} picture posts", events.len());
        }
        [_, "videos", url] => {
            // Videos for the media pass (#23): one gives its size, one
            // doesn't. Neither file exists; the box is what's tested.
            let alice = person("satori-web test alice");
            let now = Timestamp::now().as_secs();
            let sized = Tag::parse([
                "imeta",
                "url https://example.com/portrait.mp4",
                "m video/mp4",
                "dim 1080x1920",
            ])
            .unwrap();
            let events = [
                sign(
                    &alice,
                    Kind::TextNote,
                    "Platform four, filmed upright. https://example.com/portrait.mp4",
                    vec![sized],
                    now - 10,
                ),
                sign(
                    &alice,
                    Kind::TextNote,
                    "The kettle, no size given. https://example.com/kettle.mp4",
                    vec![],
                    now,
                ),
            ];
            let client = Client::default();
            client.add_relay(*url).await.expect("relay");
            client.connect().await;
            for ev in &events {
                client.send_event(ev).await.expect("send");
            }
            println!("sent {} video posts", events.len());
        }
        [_, "repost", url] => {
            // Bob reposts one of Alice's posts, with the post embedded in
            // the content as NIP-18 asks.
            let alice = person("satori-web test alice");
            let bob = person("satori-web test bob");
            let now = Timestamp::now().as_secs();
            let post = sign(
                &alice,
                Kind::TextNote,
                "Worth reposting: the 7:40 runs on time today.",
                vec![],
                now - 60,
            );
            let repost = sign(
                &bob,
                Kind::Repost,
                &post.as_json(),
                vec![Tag::event(post.id), Tag::public_key(alice.public_key())],
                now,
            );
            let client = Client::default();
            client.add_relay(*url).await.expect("relay");
            client.connect().await;
            for ev in [&post, &repost] {
                client.send_event(ev).await.expect("send");
            }
            println!("repost {}", repost.id.to_hex());
        }
        [_, "payto", url] => {
            // Carol has a zap address and a NIP-A3 list: Lightning with
            // the same address (shown once), Monero, Scruple, a testnet
            // Bitcoin address, Venmo, and a Scruple typo (left out).
            let carol = person("satori-web test carol");
            let now = Timestamp::now().as_secs();
            let profile = sign(
                &carol,
                Kind::Metadata,
                r#"{"name":"Carol","about":"Pays for the tea.","lud16":"carol@example.com"}"#,
                vec![],
                now,
            );
            let payto = |t: &str, a: &str| Tag::parse(["payto", t, a]).expect("tag");
            let list = sign(
                &carol,
                Kind::Custom(10133),
                "",
                vec![
                    payto("lightning", "carol@example.com"),
                    payto(
                        "xmr",
                        "4AdUndXHHZ6cfufTMvppY6JwXNouMBzSkbLYfpAV5Usx3skxNgYeYTRj5UzqtReoS44qo9mtmXCqY45DJ852K5Jv2684Rge",
                    ),
                    payto(
                        "scruple",
                        "xsl1:b57a37f4e83685d68bece1290c7001283c359ae51aeba25a117996a1de058173",
                    ),
                    payto("bitcoin", "tb1qw508d6qejxtdg4y5r3zarvary0c5xw7kxpjzsx"),
                    payto("venmo", "carol-tea"),
                    payto("scruple", "xsl1qtypo"),
                ],
                now,
            );
            let client = Client::default();
            client.add_relay(*url).await.expect("relay");
            client.connect().await;
            for ev in [&profile, &list] {
                client.send_event(ev).await.expect("send");
            }
            println!("{}", carol.public_key().to_bech32().expect("npub"));
        }
        [_, "post", url, ago, words] => {
            // One post by Alice, dated `ago` seconds back: for a stretch
            // the server missed while its relay was away (#45).
            let alice = person("satori-web test alice");
            let at = Timestamp::now().as_secs() - ago.parse::<u64>().expect("seconds");
            let client = Client::default();
            client.add_relay(*url).await.expect("relay");
            client.connect().await;
            let ev = sign(&alice, Kind::TextNote, words, vec![], at);
            client.send_event(&ev).await.expect("send");
            println!("post {}", ev.id.to_hex());
        }
        [_, "wallet", url] => wallet(url, "").await,
        [_, "wallet", url, mode] => wallet(url, mode).await,
        [_, "people"] => {
            for who in ["alice", "bob", "carol", "dave"] {
                let pk = person(&format!("satori-web test {who}")).public_key();
                println!("{who} {}", pk.to_bech32().unwrap());
            }
        }
        _ => panic!(
            "usage: fixtures serve <port> <ws-url> [missed] | fixtures store <ws-url> | fixtures notify <ws-url> <note-hex> | fixtures media <ws-url> | fixtures videos <ws-url> | fixtures repost <ws-url> | fixtures payto <ws-url> | fixtures post <ws-url> <seconds-ago> <words> | fixtures wallet <ws-url> | fixtures people"
        ),
    }
}
