use super::*;
use crate::bots::runtime;
use crate::store::Character;

const ATTACK: i32 = 0xa1f;
const DEXTERITY: i32 = 2636;
const STAFF: i32 = 2719;
const RING: i32 = 2749;
const AMULET: i32 = 0xb3e;

/// A real buyer controller hears one ad, then has to end up holding the advertised Staff.
/// The seller asks for a potion the buyer lacks, and by the time the buyer is back only its last ad says what it sells.
async fn buys_the_staff(name: &'static str, chests: Vec<[i32; 8]>, backpack: [i32; 8]) -> Vec<i32> {
    let (dir, app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    let (seller_owner, seller, mut packets, mut brain) = runtime::tests::actor(
        &app,
        "exchange-seller",
        "Seller",
        // A Wizard keeps the first Staff for itself.
        [STAFF, STAFF, -1, -1, -1, -1, -1, -1],
    )
    .await;
    let goods = |kind| Goods { kind, quantity: 1 };
    brain.mind.market.last_queued_ad = Some(([goods(STAFF), goods(DEXTERITY)], 0));

    let class = app.content.get(crate::content::WIZARD).unwrap();
    let mut character = Character::fresh(class).unwrap();
    character.level = 20;
    character.exp = crate::store::level_start(20).unwrap();
    character.base = app.content.classes[&character.class].caps;
    (character.hp, character.mp) = (character.base[0], character.base[1]);
    character.items[4..].copy_from_slice(&backpack);
    let identity = format!("persona:v1:{name}");
    let character = app
        .store
        .persona_character(identity, vec![character], chests, None)
        .await
        .unwrap();
    let account = character.account;
    let mut mind = Mind::new(account);
    mind.veteran_alt = true;
    mind.market.vault = Some(vec![RING; 8]);
    app.store.save_bot_mind(mind).await.unwrap();

    let position = app.world.player_view(seller).await.unwrap().position;
    let profile = Profile {
        name,
        ..ARCHETYPES[0]
    };
    let owner = app.claim(account).unwrap();
    let start = (-2, Some(position));
    runtime::launch(&app, profile, character.clone(), start, None, owner, None)
        .await
        .unwrap();
    app.world.clock.set_paused(false);
    let clock_at = app.world.clock.now();
    app.world
        .directory(move |d| {
            d.chat(
                seller,
                "wts Staff of Horror for 1 Potion of Dexterity".into(),
                clock_at,
            )
        })
        .await
        .unwrap();
    let bought = tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            let view = app.world.player_view(seller).await.unwrap();
            while let Ok(packet) = packets.try_recv() {
                crate::bots::social::receive_market(&app, &mut brain, &packet, &view)
                    .await
                    .unwrap();
            }
            crate::bots::social::market(&app, &mut brain, &view)
                .await
                .unwrap();
            let saved = app.store.load(account, character.id).await.unwrap();
            if saved.items.contains(&STAFF) {
                break saved;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the buyer never completed the purchase");
    app.stop_persona(account).await.unwrap();
    let view = app.world.player_view(seller).await.unwrap();
    let paid: Vec<i32> = view.character.items[4..]
        .iter()
        .copied()
        .filter(|k| ![-1, STAFF].contains(k))
        .collect();
    let held: Vec<i32> = app
        .store
        .vaults(account)
        .await
        .unwrap()
        .into_iter()
        .flat_map(|v| v.items)
        .chain(bought.items[4..].iter().copied())
        .filter(|k| [SPEED, ATTACK].contains(k))
        .collect();
    drop((seller_owner, app));
    std::fs::remove_dir_all(dir).unwrap();
    // What the buyer still owns proves it paid exactly once, out of its own stock.
    [paid, held].concat()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_buyer_fetches_payment_from_its_third_chest_and_returns_to_the_same_seller() {
    let mut third = [-1; 8];
    third[..2].fill(SPEED);
    // The first chest is full, as it was for all 29 live bots that had forgotten the others.
    let chests = vec![[RING; 8], [-1; 8], third];
    assert_eq!(
        buys_the_staff("Fetcher", chests, [-1; 8]).await,
        [SPEED, SPEED],
        "one Speed paid, one kept"
    );
}

#[test]
fn overpayment_is_the_smallest_cover_and_at_most_twice_the_top_price() {
    let c = crate::world::test_content();
    let g = |kind, quantity| Goods { kind, quantity };
    for (pay, item, allowed) in [
        (g(ATTACK, 1), g(STAFF, 1), true),
        (g(ATTACK, 2), g(STAFF, 1), false),
        (g(SPEED, 2), g(STAFF, 1), false),
        (g(DEFENSE, 1), g(STAFF, 1), false),
        (g(ATTACK, 1), g(2563, 1), false),
        (g(ATTACK, 1), g(SPEED, 1), false),
    ] {
        assert_eq!(
            fair(&[pay.clone(), item.clone()], &c),
            allowed,
            "{pay:?} for {item:?}"
        );
        assert_eq!(
            fair(&[item.clone(), pay.clone()], &c),
            allowed,
            "{item:?} for {pay:?}"
        );
    }
    assert!(
        bounded_quote(&g(STAFF, 1), &g(ATTACK, 8), &c).is_none(),
        "a seller never asks for the overpayment"
    );
    // A bot can both own Speed and need it; the soak stopped controllers on "1 spd for 1 spd".
    assert!(bounded_quote(&g(SPEED, 8), &g(SPEED, 8), &c).is_none());
}

fn said(name: &str, text: &str) -> Packet {
    let mut w = crate::wire::Writer::new();
    w.utf(name).i32(9).i32(0).u8(5).utf("").utf(text).utf("");
    Packet {
        id: wire::TEXT,
        body: w.0,
    }
}

#[test]
fn an_amulet_is_never_quoted_bought_or_taken_as_payment() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    v.map.template = Some("nexus".into());
    let seller = &mut v.objects[0];
    (seller.id, seller.account, seller.name) = (9, Some(2), "Seller".into());
    (seller.equipped, seller.position) = (vec![-1; 4], v.position);
    v.character.items[4..6].copy_from_slice(&[AMULET, LIFE]);
    let mut market = Market {
        vault: Some([[AMULET; 4], [LIFE; 4]].concat()),
        ..Market::default()
    };
    let quotes = market.quotes(&v, &c, None).unwrap();
    assert!(
        quotes.iter().flatten().all(|g| g.kind != AMULET),
        "{quotes:?}"
    );
    for ad in [
        "wts amulet of resurrection for 1 life",
        "buying amulet of resurrection for 1 life",
        "wts staff of horror for amulet of resurrection",
    ] {
        market.receive(&said("Seller", ad), &v, &c, None).unwrap();
        assert!(market.incoming.is_none() && market.errand.is_none(), "{ad}");
    }
    let mut items = vec![-1; 12];
    items[4..6].copy_from_slice(&[SPEED, AMULET]);
    let mut offer = [false; 12];
    offer[4..6].fill(true);
    let speed = Goods {
        kind: SPEED,
        quantity: 1,
    };
    assert!(
        !pays(&c, &speed, &items, &offer),
        "a window with an amulet added is refused"
    );
}

#[test]
fn a_demon_blade_is_never_advertised_sold_or_paid() {
    let blade = 3073;
    let (c, mut v) = crate::bots::quest_tests::fixture();
    v.map.template = Some("nexus".into());
    let person = &mut v.objects[0];
    (person.id, person.account, person.name) = (9, Some(2), "Person".into());
    (person.equipped, person.position) = (vec![-1; 4], v.position);
    v.character.items[4] = blade;
    let mut market = Market {
        name: "Holder".into(),
        trader: true,
        ..Market::default()
    };
    let (grid, mut rng) = (Grid::terrain(&v), rand::rngs::StdRng::seed_from_u64(1));
    assert_eq!(
        market.quotes(&v, &c, None).unwrap(),
        Vec::<[Goods; 2]>::new()
    );
    assert!(
        market
            .decide(&v, &c, None, &grid, &mut rng)
            .unwrap()
            .is_none()
    );
    // The guide values the blade at 14 def or 2 life, so the second offer is fair by its price.
    for offer in [
        "buying demon blade 14 def",
        "buying demon blade 2 life",
        "wtb demon blade",
    ] {
        market
            .receive(&said("Person", offer), &v, &c, None)
            .unwrap();
        assert!(
            market.incoming.is_none() && market.outgoing.is_none(),
            "{offer}"
        );
    }
    let life = Goods {
        kind: LIFE,
        quantity: 2,
    };
    let sale = [
        Goods {
            kind: blade,
            quantity: 1,
        },
        life,
    ];
    assert!(
        fair(&sale, &c),
        "only the withholding rule refuses this price"
    );
    market.incoming = Some(Incoming::outbound(&v, 9, 2, "Person".into(), sale));
    assert!(matches!(
        market.incoming_action(&v, &c, None).unwrap(),
        Some(crate::world::TradeAction::Cancel)
    ));
    assert_eq!(market.verified_surplus(&v, &c, None, blade).unwrap(), 0);
}

#[test]
fn a_buyer_whose_seller_left_offers_its_goods_to_everyone() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    v.map.template = Some("nexus".into());
    v.objects.clear();
    v.character.items[4] = SPEED;
    let mut market = Market::default();
    let quote = [SPEED, STAFF].map(|kind| Goods { kind, quantity: 1 });
    market.begin_errand(&v, 2, quote);
    let (grid, mut rng) = (Grid::terrain(&v), rand::rngs::StdRng::seed_from_u64(1));
    market.decide(&v, &c, None, &grid, &mut rng).unwrap();
    assert!(market.errand.is_none(), "nobody is left to return to");
    assert!(market.session.is_some(), "the trip becomes a market visit");
}

/// VPS client, Dec 30 2026: "sry cant do that trade", "Trade successful.", "tyvm".
#[tokio::test(flavor = "multi_thread")]
async fn a_trade_that_goes_through_while_the_bot_confirms_again_gets_thanks_and_no_apology() {
    let (dir, app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    let bag = [STAFF, STAFF, -1, -1, -1, -1, -1, -1];
    let (_a, id, mut packets, mut brain) =
        runtime::tests::actor(&app, "confirms", "Seller", bag).await;
    let (_b, person, _output, _) = runtime::tests::actor(
        &app,
        "pays",
        "Buyer",
        [DEXTERITY, -1, -1, -1, -1, -1, -1, -1],
    )
    .await;
    app.world
        .for_player(id)
        .call(move |w| {
            let buyer = w.players.get_mut(&person).unwrap();
            buyer.controller = crate::world::Controller::Human;
            w.players.get_mut(&person).unwrap().pos = w.players[&id].pos;
            w.updates(id, true)
        })
        .await
        .unwrap();
    let view = || async { app.world.player_view(id).await.unwrap() };
    let v = view().await;
    let account = app.world.player_view(person).await.unwrap().session.account;
    let quote = [STAFF, DEXTERITY].map(|kind| Goods { kind, quantity: 1 });
    brain.mind.market.people = [person].into();
    brain.mind.market.incoming = Some(Incoming::outbound(
        &v,
        person,
        account,
        "Buyer".into(),
        quote,
    ));
    app.world
        .for_player(id)
        .call(move |w| w.request_trade(person, "Seller".into()))
        .await
        .unwrap();
    let pay = std::array::from_fn(|slot| slot == 4);
    let mut offered = false;
    app.world.clock.set_paused(false);
    let accepted = tokio::time::timeout(Duration::from_secs(20), async {
        while brain.mind.market.pending_trade.is_none() {
            let v = view().await;
            while let Ok(packet) = packets.try_recv() {
                crate::bots::social::receive_market(&app, &mut brain, &packet, &v)
                    .await
                    .unwrap();
            }
            crate::bots::social::market(&app, &mut brain, &v)
                .await
                .unwrap();
            if brain.mind.market.trade.is_some() && !offered {
                offered = true;
                app.world
                    .for_player(id)
                    .call(move |w| w.change_trade(person, pay))
                    .await
                    .unwrap();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    accepted.await.expect("the bot never confirmed");
    app.world.clock.set_paused(true);
    // What it wants to say stays in `outgoing`.
    brain.mind.market.outgoing = None;
    brain.mind.market.next_message_ms = u64::MAX;
    // The bot looks, the buyer confirms, and only then the bot confirms again.
    let looked = view().await;
    let mine = brain.mind.market.trade.as_ref().unwrap().offers[0];
    let plan = app
        .world
        .for_player(id)
        .call(move |w| Ok(w.accept_trade(person, pay, mine)?.unwrap()))
        .await
        .unwrap();
    let mut confirm = async |when: &str| {
        crate::bots::social::market(&app, &mut brain, &looked)
            .await
            .unwrap();
        assert_eq!(brain.mind.market.outgoing, None, "{when}");
        assert!(brain.mind.market.incoming.is_some(), "{when}");
    };
    confirm("while the trade is being saved").await;
    crate::server::persist_trade(&app, plan).await.unwrap();
    confirm("before it reads that the trade went through").await;
    let v = view().await;
    while let Ok(packet) = packets.try_recv() {
        crate::bots::social::receive_market(&app, &mut brain, &packet, &v)
            .await
            .unwrap();
    }
    assert!(brain.mind.market.incoming.is_none());
    crate::bots::social::market(&app, &mut brain, &v)
        .await
        .unwrap();
    assert_eq!(brain.mind.market.outgoing.as_ref().unwrap().text, "ty");
    assert!(v.character.items[4..].contains(&DEXTERITY));
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

/// In the client, Dec 30 2026: "ill take it" reached a bot in the middle of its next ad, and its yes was never sent.
#[tokio::test]
async fn an_answer_to_a_person_replaces_the_ad_being_typed_and_is_sent() {
    let (dir, app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    let stock = [2771, -1, -1, -1, -1, -1, -1, -1];
    let (_owner, id, _out, mut brain) =
        crate::bots::runtime::tests::actor(&app, "typing", "Trader", stock).await;
    let (_peer, peer, mut inbox, _) =
        crate::bots::runtime::tests::actor(&app, "buyer", "Peer", [-1; 8]).await;
    let mut told = None;
    for second in 0..60 {
        let v = app
            .world
            .directory(move |d| {
                d.tick += 20;
                let w = d.worlds.get_mut(&-2).unwrap();
                w.players.get_mut(&peer).unwrap().pos = w.players[&id].pos;
                (0..20).for_each(|_| w.step());
                d.player_view(id)
            })
            .await
            .unwrap();
        brain.advance_composition(&app, &v).await.unwrap();
        let market = &mut brain.mind.market;
        if second == 0 {
            let q = ["dhide", "1 spd"].map(|goods| parse_goods(goods, &app.content).unwrap());
            market.people = [peer].into();
            (market.seat, market.vault) = (Some(tile(v.position)), Some(vec![-1; 8]));
            market.session = Some(MarketSession {
                anchor: tile(v.position),
                until: u64::MAX,
                next_move: u64::MAX,
                destination: None,
                unsold_quote: None,
                quiet: false,
            });
            market.queue("wts 1 dhide for 1 spd".into(), Channel::Local);
            (market.quote, market.last_queued_ad) = (Some(q.clone()), Some((q, v.elapsed_ms)));
        } else if second == 2 {
            let offer = text_packet("Peer", peer, "", "ill take it");
            assert!(market.receive(&offer, &v, &app.content, None).unwrap());
            assert!(
                brain
                    .composing(crate::bots::composer::Source::Market)
                    .is_some()
            );
        }
        crate::bots::social::market(&app, &mut brain, &v)
            .await
            .unwrap();
        while let Ok(packet) = inbox.try_recv() {
            let words = String::from_utf8_lossy(&packet.body).to_lowercase();
            if packet.id == wire::TEXT && words.contains("dhide") {
                told.get_or_insert(second);
            }
        }
    }
    assert!(told.is_some_and(|at| (4..30).contains(&at)), "{told:?}");
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}
