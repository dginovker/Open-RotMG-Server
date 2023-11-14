use super::*;

fn goods(kind: i32, quantity: u8) -> Goods {
    Goods { kind, quantity }
}

#[test]
fn quotes_and_fairness_share_ranges_and_native_whole_item_bounds() {
    let c = crate::world::test_content();
    let mana = bounded_quote(&goods(2794, 1), &goods(DEFENSE, 8), &c).unwrap();
    assert_eq!(mana, [goods(2794, 1), goods(DEFENSE, 3)]);
    assert!(fair(&mana, &c));
    assert!(fair(&[goods(2794, 1), goods(DEFENSE, 4)], &c));
    assert!(!fair(&[goods(2794, 1), goods(DEFENSE, 5)], &c));
    assert!(bounded_quote(&goods(2794, 1), &goods(DEFENSE, 2), &c).is_none());
    assert_eq!(
        bounded_quote(&goods(SPEED, 8), &goods(DEFENSE, 1), &c),
        Some([goods(SPEED, 3), goods(DEFENSE, 1)])
    );
    assert!(!fair(&[goods(SPEED, 5), goods(DEFENSE, 1)], &c));
    assert!(fair(&[goods(2719, 1), goods(SPEED, 1)], &c));
    assert!(!fair(&[goods(2719, 3), goods(SPEED, 4)], &c));
    assert!(
        !fair(&[goods(2719, 4), goods(2585, 3)], &c),
        "shared SPD uncertainty cancels between two one-SPD items"
    );
    assert!(!fair(&[goods(DEFENSE, 5), goods(LIFE, 1)], &c));
    assert!(fair(&[goods(DEFENSE, 7), goods(LIFE, 1)], &c));
    // Crystal Sword's catalog value replaces the old one/two-potion tier override.
    assert_eq!(
        bounded_quote(&goods(2563, 1), &goods(DEFENSE, 8), &c),
        Some([goods(2563, 1), goods(DEFENSE, 3)])
    );
    assert!(!fair(&[goods(2563, 1), goods(DEFENSE, 1)], &c));
    assert!(bounded_quote(&goods(1826, 1), &goods(DEFENSE, 16), &c).is_none());
    assert_eq!(
        bounded_quote(&goods(1826, 1), &goods(LIFE, 8), &c),
        Some([goods(1826, 1), goods(LIFE, 2)])
    );
    for kind in [2721, 2727, 2806, 2784, 2878, 65535, -1] {
        assert!(bounded_quote(&goods(kind, 8), &goods(DEFENSE, 8), &c).is_none());
        assert!(!fair(&[goods(DEFENSE, 1), goods(kind, 1)], &c));
    }
    assert!(!fair(&[goods(DEFENSE, 0), goods(LIFE, 1)], &c));
    assert!(!fair(&[goods(DEFENSE, 14), goods(LIFE, 2)], &c));
    assert_eq!(parse_goods("2 t4 scepters", &c), Some(goods(0xb31, 2)));
    assert_eq!(
        parse_goods("t10 staff", &c),
        parse_goods("staff of diabolic secrets", &c)
    );
    assert!(parse_goods("t4 ring", &c).is_none() && parse_goods("t9 armor", &c).is_none());
    assert!(parse_quote("wts 1 Crystal Sword for 3 def", &c).is_some());
    assert!(parse_quote("wts 1 Crystal Sword for 1 def + 1 life", &c).is_none());
    // "SELLING DIA FOR 3 DEF": the price list's short names are the ones players typed.
    let staff = parse_quote("wts t10 staff for 3 def", &c);
    assert!(staff.is_some() && parse_quote("wts 1 dia for 3 def", &c) == staff);
}

#[tokio::test]
async fn live_quote_uses_only_actual_spare_inventory_and_shared_values() {
    let (dir, app) = crate::server::test_app();
    app.world.clock.set_paused(true);
    let (_owner, id, _output, _brain) = crate::bots::runtime::tests::actor(
        &app,
        "researched-quote",
        "Trader",
        [2563, SPEED, SPEED, SPEED, -1, -1, -1, -1],
    )
    .await;
    let view = app.world.player_view(id).await.unwrap();
    let market = Market {
        name: "Trader".into(),
        ..Market::default()
    };
    let quote = market.quote(&view, &app.content, None).unwrap().unwrap();
    assert!(fair(&quote, &app.content));
    assert!(
        market
            .spare(&view, &app.content, None, quote[0].kind)
            .unwrap()
            >= quote[0].quantity
    );
    assert!(
        market
            .wanted(&view, &app.content, None, quote[1].kind)
            .unwrap()
            >= quote[1].quantity
    );
    assert_eq!(
        app.world.player_view(id).await.unwrap().character.items,
        view.character.items,
        "valuation never seeds or mutates inventory"
    );
    drop(app);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsold_visit_exposes_a_different_held_kind_next_visit() {
    let (c, mut v) = nexus_peer([2749, 2749, 2585, -1, -1, -1, -1, -1]);
    let initial_stock = v.character.items.clone();
    let grid = Grid::terrain(&v);
    let mut rng = rand::rngs::StdRng::seed_from_u64(73);
    let mut market = Market {
        name: "Trader".into(),
        trader: true,
        ..Market::default()
    };
    let ad = |market: &mut Market, v: &mut PlayerView, rng: &mut rand::rngs::StdRng| {
        market.decide(v, &c, None, &grid, rng).unwrap();
        v.position = center(market.session.as_ref().unwrap().anchor);
        market.decide(v, &c, None, &grid, rng).unwrap();
        let message = market.outgoing.take().expect("visit publishes a quote");
        assert!(market.message_current(&message, v, &c, None).unwrap());
        let q = parse_quote(&message.text, &c).unwrap();
        assert!(fair(&q, &c));
        assert!(market.spare(v, &c, None, q[0].kind).unwrap() >= q[0].quantity);
        q
    };
    let first = ad(&mut market, &mut v, &mut rng);
    v.elapsed_ms += 40_000;
    assert_eq!(
        ad(&mut market, &mut v, &mut rng),
        first,
        "no rotation within a visit"
    );
    v.elapsed_ms = market.session.as_ref().unwrap().until;
    assert!(
        market
            .decide(&v, &c, None, &grid, &mut rng)
            .unwrap()
            .is_none()
    );
    assert!(
        market
            .decide(&v, &c, None, &grid, &mut rng)
            .unwrap()
            .is_none()
    );

    let mut next: Market = serde_json::from_value(serde_json::to_value(&market).unwrap()).unwrap();
    next.name.clone_from(&market.name);
    next.trader = true;
    next.bind();
    let second = ad(&mut next, &mut v, &mut rng);
    assert_eq!(
        BTreeSet::from([first[0].kind, second[0].kind]),
        BTreeSet::from([2585, 2749])
    );
    assert_eq!(v.character.items, initial_stock);
}

#[test]
fn item_funds_ignore_cached_vault_and_prepare_only_live_owned_stock() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let mut chest = v.objects.remove(0);
    v.objects.clear();
    v.character.items[4..6].fill(DEFENSE);
    let mut m = Market {
        vault: Some(vec![DEFENSE; 8]),
        ..Market::default()
    };
    m.observe_goal(&v, &c, None, Some(2794)).unwrap();
    assert!(m.quote(&v, &c, None).unwrap().is_none());
    let grid = Grid::terrain(&v);
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    assert!(m.decide(&v, &c, None, &grid, &mut rng).unwrap().is_none());
    assert_eq!(m.target, Some(2794));
    assert_eq!(
        m.resource_payload().unwrap()["reason"],
        "saving_continue_hunt_loot"
    );
    v.map.name = "Vault".into();
    v.map.template = Some("vault".into());
    chest.id = 42;
    chest.kind = 0x504;
    chest.position = v.position;
    chest.contents = vec![DEFENSE, -1, -1, -1, -1, -1, -1, -1];
    v.objects.push(chest);
    let buy = [goods(DEFENSE, 3), goods(2794, 1)];
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(buy.clone()));
    let d = m.decide(&v, &c, None, &grid, &mut rng).unwrap().unwrap();
    assert!(
        matches!(&d.item, Some(Action::Swap { from, to }) if from.object == 42 && from.kind == DEFENSE && to.kind == -1)
    );
    assert!(cctv::reason(crate::bots::Activity::Trade, &d, &v, &c).contains("withdrawing"));
    assert_eq!(
        v.character.items[6], -1,
        "selection is not a committed withdrawal"
    );
    v.character.items[6] = DEFENSE;
    v.character.inventory_revision += 1;
    v.objects[0].contents[0] = -1;
    let d = m.decide(&v, &c, None, &grid, &mut rng).unwrap().unwrap();
    assert!(matches!(d.journey, Some(Journey::Nexus)));
    v.map.name = "Nexus".into();
    v.map.template = Some("nexus".into());
    v.objects.clear();
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(buy.clone()));
    assert!(m.decide(&v, &c, None, &grid, &mut rng).unwrap().is_some());
    assert!(
        m.session.is_some() && !m.trader,
        "funded purpose bypasses random persona admission"
    );
    v.position = center(m.session.as_ref().unwrap().anchor);
    m.decide(&v, &c, None, &grid, &mut rng).unwrap();
    assert!(m.outgoing.is_some());
    v.elapsed_ms = m.session.as_ref().unwrap().until;
    assert!(m.decide(&v, &c, None, &grid, &mut rng).unwrap().is_none());
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(buy));
    assert!(
        m.last_unsold_kind.is_none(),
        "exact acquisition never rotates"
    );
    v.character.items[6] = -1;
    assert!(
        m.quote(&v, &c, None).unwrap().is_none(),
        "no optimistic wallet after preparation"
    );
}

#[test]
fn goal_reserves_surplus_currency_not_personal_potion_keeps() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    v.objects.clear();
    v.character.items[4..8].copy_from_slice(&[DEFENSE, DEFENSE, 2613, SPEED]);
    let mut m = Market::default();
    m.observe_goal(&v, &c, None, Some(2794)).unwrap();
    assert_eq!(m.spendable_surplus(&v, &c, None, DEFENSE).unwrap(), 0);
    assert_eq!(m.verified_surplus(&v, &c, None, 2613).unwrap(), 0);
    assert!(
        matches!(
            progression::consume(&v, &c, &m, None).unwrap(),
            Some(Action::Use { slot: 6, .. })
        ),
        "personal Wisdom remains usable while actual DEF/SPD savings are protected"
    );
    v.character.items[8] = DEFENSE;
    assert!(matches!(
        m.resources(&v, &c, None).unwrap().unwrap().state,
        AcquisitionState::Funded { .. }
    ));
    assert_eq!(m.spendable_surplus(&v, &c, None, SPEED).unwrap(), 1);
    assert!(
        m.can_use(&v, &c, None, SPEED).unwrap(),
        "funded reservation is not a blanket cash lock"
    );
    assert!(!m.can_use(&v, &c, None, DEFENSE).unwrap());
}

#[test]
fn maxed_liquid_loot_can_replace_junk_but_not_reserved_cash_or_locked_quotes() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let mut bag = v.objects.remove(0);
    v.objects.clear();
    v.character.base_stats[4] = c.classes[&v.character.class].caps[4];
    let junk = 2620;
    assert!(progression::junk(&v, &c, junk, None).unwrap());
    v.character.items[4..].fill(junk);
    v.character.items[4..7].copy_from_slice(&[DEFENSE, DEFENSE, 2613]);
    bag.kind = 0x500;
    bag.contents = vec![SPEED];
    let mut m = Market::default();
    m.observe_goal(&v, &c, None, Some(2719)).unwrap();
    assert!(
        progression::pickup(&v, &c, &bag, None, None)
            .unwrap()
            .is_none()
    );
    let action = progression::pickup(&v, &c, &bag, None, Some(&m)).unwrap();
    assert!(
        matches!(action, Some(Action::Swap { from, to }) if from.kind == SPEED && to.kind == junk)
    );
    let quote = [goods(DEFENSE, 1), goods(SPEED, 3)];
    m.quote = Some(quote.clone());
    m.incoming = Some(Incoming::outbound(&v, 9, 2, "Peer".into(), quote.clone()));
    m.observe_goal(&v, &c, None, Some(2794)).unwrap();
    assert_eq!(m.quote, Some(quote.clone()));
    assert_eq!(m.incoming.as_ref().unwrap().quote, Some(quote));
    assert_eq!(m.spendable_surplus(&v, &c, None, DEFENSE).unwrap(), 0);
    assert!(progression::consume(&v, &c, &m, None).unwrap().is_none());
    assert!(
        progression::pickup(&v, &c, &bag, None, Some(&m))
            .unwrap()
            .is_none()
    );
}

#[test]
fn pickup_does_not_exchange_identical_or_equally_useful_market_rings() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let mut bag = v.objects.remove(0);
    let health = 2749;
    let defense = 2744;
    v.character.items[3] = health;
    bag.kind = 0x500;
    let mut m = Market::default();
    m.observe_goal(&v, &c, None, Some(2705)).unwrap();
    for (carried, dropped) in [(health, health), (health, defense), (defense, health)] {
        v.character.items[4..].fill(carried);
        bag.contents = vec![dropped];
        assert!(m.gathers(&c, dropped));
        assert!(m.can_use(&v, &c, None, carried).unwrap());
        let action = progression::pickup(&v, &c, &bag, None, Some(&m)).unwrap();
        assert!(
            action.is_none(),
            "no gain from exchanging rings: {action:?}"
        );
    }
    bag.contents = vec![defense];
    v.character.items[4] = -1;
    assert!(
        matches!(progression::pickup(&v, &c, &bag, None, Some(&m)).unwrap(),
            Some(Action::Swap { from, to }) if from.kind == defense && to.slot == 4 && to.kind == -1),
        "another copy can still increase market stock"
    );
}

#[test]
fn goal_bank_prepares_carried_surplus_and_refuses_keeps_that_cannot_fit() {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let dex = 2636;
    let index = progression::potion_index(&c, dex).unwrap().unwrap();
    v.character.base_stats[index] = c.classes[&v.character.class].caps[index] - 1;
    v.character.items[4..].fill(-1);
    v.map.name = "Vault".into();
    v.map.template = Some("vault".into());
    let mut chest = v.objects.remove(0);
    v.objects.clear();
    chest.id = 42;
    chest.kind = 0x504;
    chest.position = v.position;
    chest.contents = vec![dex, dex, -1, -1, -1, -1, -1, -1];
    v.objects.push(chest);
    let mut m = Market::default();
    m.observe_goal(&v, &c, None, Some(2744)).unwrap();
    let buy = [goods(dex, 1), goods(2744, 1)];
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(buy.clone()));
    let grid = Grid::terrain(&v);
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    for expected_slot in [4, 5] {
        let d = m.decide(&v, &c, None, &grid, &mut rng).unwrap().unwrap();
        assert!(
            d.journey.is_none(),
            "one carried personal keep is not prepared payment"
        );
        let Some(Action::Swap { from, to }) = d.item else {
            panic!("expected live withdrawal");
        };
        assert_eq!(
            (from.object, from.kind, to.object, to.slot, to.kind),
            (42, dex, v.session.player, expected_slot, -1)
        );
        v.character.items[to.slot] = from.kind;
        v.objects[0].contents[from.slot] = to.kind;
        v.character.inventory_revision += 1;
    }
    let d = m.decide(&v, &c, None, &grid, &mut rng).unwrap().unwrap();
    assert!(matches!(d.journey, Some(Journey::Nexus)));
    let mut chest = v.objects.remove(0);
    v.map.name = "Nexus".into();
    v.map.template = Some("nexus".into());
    m.bind();
    m.set_target(Some(2744));
    assert_eq!(
        m.quote(&v, &c, None).unwrap(),
        Some(buy.clone()),
        "carried-only reentry retains the verified spare"
    );

    v.map.name = "Vault".into();
    v.map.template = Some("vault".into());
    v.character.base_stats[index] = c.classes[&v.character.class].caps[index] - 8;
    v.character.items[4..].fill(dex);
    chest.contents[0] = dex;
    v.objects.push(chest);
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(buy));
    assert!(
        m.decide(&v, &c, None, &grid, &mut rng).unwrap().is_none(),
        "eight keeps plus payment cannot fit; do not cycle the same coin"
    );
    assert!(m.quote.is_none() && !m.reserves_stock());
    assert!(v.character.items[4..].iter().all(|kind| *kind == dex));
    assert_eq!(v.objects[0].contents[0], dex);
    assert!(
        matches!(
            progression::consume(&v, &c, &m, None).unwrap(),
            Some(Action::Use { slot: 4, .. })
        ),
        "refused preparation leaves ordinary personal consumption available"
    );
}

const DEX: i32 = 2636;

pub(super) fn nexus_peer(stock: [i32; 8]) -> (Content, PlayerView) {
    let (c, mut v) = crate::bots::quest_tests::fixture();
    v.map.name = "Nexus".into();
    v.map.template = Some("nexus".into());
    v.character.items[4..].copy_from_slice(&stock);
    let peer = &mut v.objects[0];
    (peer.id, peer.account, peer.name) = (9, Some(2), "Peer".into());
    peer.equipped = vec![-1; 4];
    peer.position = v.position;
    (c, v)
}

#[test]
fn a_trader_out_of_sight_of_the_vault_portal_walks_back_to_where_it_arrived() {
    let (c, mut v) = nexus_peer([-1; 8]);
    let grid = Grid::terrain(&v);
    let mut rng = rand::rngs::StdRng::seed_from_u64(73);
    let arrival = v.position;
    let mut market = Market {
        name: "Trader".into(),
        seat: Some(tile(arrival)),
        vault: Some(vec![2749; 8]),
        ..Market::default()
    };
    v.position.x += 5.;
    for _ in 0..20 {
        // Live-like soak: a trader stood frozen for 39 minutes, opening a session on every decision.
        let d = market.decide(&v, &c, None, &grid, &mut rng).unwrap();
        assert!(market.preparing && market.session.is_some());
        v.position = d.unwrap().movement.expect("walks back");
        if v.position.distance(center(tile(arrival))) <= 1. {
            break;
        }
    }
    let portal = &mut v.objects[0];
    (portal.kind, portal.account, portal.usable) = (0x720, None, true);
    portal.equipped.clear();
    portal.position.x += 3.;
    let d = market.decide(&v, &c, None, &grid, &mut rng).unwrap();
    assert_eq!(d.unwrap().goal, Goal::Portal(9));
}

pub(super) fn peer_said(text: &str) -> Packet {
    let mut w = crate::wire::Writer::new();
    w.utf("Peer").i32(9).i32(0).u8(5).utf("").utf(text).utf("");
    Packet {
        id: wire::TEXT,
        body: w.0,
    }
}

fn wts(q: &[Goods; 2], c: &Content) -> String {
    format!(
        "wts {} for {}",
        goods_text(&q[0], c).unwrap(),
        goods_text(&q[1], c).unwrap()
    )
}

#[test]
fn nexus_market_spaces_unchanged_ads_without_delaying_changed_terms() {
    let first = [goods(2585, 1), goods(SPEED, 1)];
    let changed = [goods(2571, 1), goods(SPEED, 1)];
    let (c, mut v) = nexus_peer([first[0].kind, -1, -1, -1, -1, -1, -1, -1]);
    let mut market = Market {
        name: "Trader".into(),
        session: Some(MarketSession {
            anchor: tile(v.position),
            until: 60_000,
            next_move: 60_000,
            destination: None,
            unsold_quote: None,
            quiet: false,
        }),
        quote: Some(first.clone()),
        ..Market::default()
    };
    let grid = Grid::terrain(&v);
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    let mut ad_at = |market: &mut Market, v: &mut PlayerView, elapsed_ms| {
        v.elapsed_ms = elapsed_ms;
        let decision = market
            .decide(v, &c, None, &grid, &mut rng)
            .unwrap()
            .expect("the funded trader remains in the market");
        assert_eq!(decision.goal, Goal::Wait);
        market.outgoing.take().map(|ad| {
            assert_eq!(ad.channel, Channel::Local);
            parse_quote(&ad.text, &c).expect("advertisement has real trade terms")
        })
    };

    assert_eq!(ad_at(&mut market, &mut v, 0), Some(first.clone()));
    assert_eq!(
        ad_at(&mut market, &mut v, 9_000),
        None,
        "unchanged terms should not repeat at this trader's normal posting interval"
    );
    assert_eq!(ad_at(&mut market, &mut v, 26_999), None);
    assert_eq!(ad_at(&mut market, &mut v, 27_000), Some(first));

    v.character.items[4] = changed[0].kind;
    market.quote = Some(changed.clone());
    assert_eq!(ad_at(&mut market, &mut v, 35_999), None);
    assert_eq!(ad_at(&mut market, &mut v, 36_000), Some(changed.clone()));

    let mut brain = Brain::new(ARCHETYPES[0], &v);
    let mut facts = |market: Market| {
        brain.mind.market = market;
        let peer = crate::bots::conversation::Peer::seen(&v.objects[0]).unwrap();
        let request = (brain.whisper_request(
            "whats ur price",
            &peer,
            &v,
            &c,
            false,
            &mut crate::bots::adventures::Society::default(),
        ))
        .unwrap();
        let facts = request.payload["scene"]["messages"][0]["content"].as_str();
        let answer = request.answer.map(|a| a.reply.to_lowercase());
        (facts.unwrap().to_owned(), answer)
    };
    let give = goods_text(&changed[0], &c).unwrap().to_lowercase();
    let (told, answer) = facts(market.clone());
    assert_eq!(answer, Some(format!("{give} for 1 spd")));
    let offer = format!("You are selling {give} for 1 spd, not less");
    assert!(told.contains(&offer), "{told}");
    market.session = None;
    let (told, answer) = facts(market);
    assert_eq!(answer, None);
    assert!(told.contains("You are not selling anything now."), "{told}");
}

#[test]
fn fair_non_mirrored_peer_quote_opens_trade_and_overpay_is_refused() {
    let (c, v) = nexus_peer([SPEED; 8]);
    let objective = bounded_quote(&goods(SPEED, 8), &goods(DEFENSE, 8), &c).unwrap();
    let mut m = Market {
        name: "Trader".into(),
        quote: Some(objective.clone()),
        ..Market::default()
    };
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(objective));
    let terms = bounded_quote(&goods(DEX, 8), &goods(SPEED, 8), &c).unwrap();
    let overpay = [terms[0].clone(), goods(SPEED, 8)];
    assert!(!fair(&overpay, &c));
    assert!(
        m.receive(&peer_said(&wts(&overpay, &c)), &v, &c, None)
            .unwrap()
    );
    assert!(m.incoming.is_none() && m.outgoing.is_none());
    assert!(
        m.receive(&peer_said(&wts(&terms, &c)), &v, &c, None)
            .unwrap()
    );
    let incoming = m.incoming.expect("fair wanted quote opens a trade");
    assert_eq!((incoming.player, incoming.account), (9, 2));
    assert_eq!(incoming.quote, Some([terms[1].clone(), terms[0].clone()]));
}

#[test]
fn buy_order_is_answered_from_spare_stock_outside_own_quote() {
    let (c, v) = nexus_peer([
        SPEED, SPEED, SPEED, SPEED, DEFENSE, DEFENSE, DEFENSE, DEFENSE,
    ]);
    let objective = bounded_quote(&goods(SPEED, 4), &goods(DEX, 8), &c).unwrap();
    let mut m = Market {
        name: "Trader".into(),
        quote: Some(objective.clone()),
        ..Market::default()
    };
    assert_eq!(m.quote(&v, &c, None).unwrap(), Some(objective));
    assert!(m.receive(&peer_said("wtb def"), &v, &c, None).unwrap());
    assert!(m.incoming.is_none(), "interest is not a price");
    let counter = m.quote.clone().unwrap();
    assert_eq!(counter[0].kind, DEFENSE);
    assert!(fair(&counter, &c));
    let reply = m.outgoing.clone().unwrap();
    let terms = wts(&counter, &c);
    assert_eq!(reply.text, terms.replacen("wts", "offer", 1));
    assert!(m.message_current(&reply, &v, &c, None).unwrap());
}

#[test]
fn windows_pay_with_asked_goods_or_one_money_kind_worth_at_least_as_much() {
    let c = crate::world::test_content();
    let window = |want: Goods, offered: &[i32]| {
        let mut items = vec![-1; 12];
        let mut offer = [false; 12];
        for (i, kind) in offered.iter().enumerate() {
            (items[4 + i], offer[4 + i]) = (*kind, true);
        }
        pays(&c, &want, &items, &offer)
    };
    assert!(window(goods(SPEED, 1), &[SPEED]));
    assert!(window(goods(SPEED, 1), &[SPEED, SPEED]));
    assert!(!window(goods(SPEED, 2), &[SPEED]));
    assert!(
        window(goods(SPEED, 1), &[DEX]),
        "DEX is worth at least a SPD's highest value"
    );
    assert!(window(goods(SPEED, 1), &[0xa1f]));
    assert!(window(goods(DEX, 1), &[SPEED, SPEED]));
    assert!(
        !window(goods(DEX, 1), &[SPEED]),
        "a SPD may be worth less than a DEX"
    );
    assert!(
        !window(goods(SPEED, 1), &[0xa1f, DEX]),
        "mixed baskets stay unpriced"
    );
    assert!(
        !window(goods(SPEED, 1), &[2563]),
        "ordinary gear is not money"
    );
    assert!(!window(goods(SPEED, 1), &[]));
}

#[test]
fn windows_paying_the_asked_potion_plus_another_potion_are_accepted() {
    // Report: Doc asked 1 Potion of Attack for 2 Golden Shields, then refused Defense + Attack.
    let c = crate::world::test_content();
    let mut items = vec![-1; 12];
    let mut offer = [false; 12];
    for (i, kind) in [DEFENSE, 0xa1f].into_iter().enumerate() {
        (items[4 + i], offer[4 + i]) = (kind, true);
    }
    assert!(pays(&c, &goods(0xa1f, 1), &items, &offer));
    items[5] = 2563;
    assert!(
        !pays(&c, &goods(0xa1f, 1), &items, &offer),
        "ordinary gear is not money"
    );
}

#[test]
fn bots_never_offer_ordinary_gear_as_payment_for_gear() {
    // Live: a bot offered 2 Rings of Superior Health for a Ring of Paramount Health; the footage only shows gear sold for potions or money items.
    let c = crate::world::test_content();
    assert!(bounded_quote(&goods(0xabd, 8), &goods(0xac5, 1), &c).is_none());
    assert!(bounded_quote(&goods(0xabd, 1), &goods(SPEED, 8), &c).is_some());
}

#[test]
fn vault_stock_is_fetched_for_a_buyer_and_a_full_vault_trades_speed_up() {
    // Live: 34 of 34 bot sessions ended without a buyer; stock in a Vault was never offered to one.
    let (c, v) = nexus_peer([-1; 8]);
    let mut m = Market {
        name: "Trader".into(),
        vault: Some(vec![DEFENSE, DEFENSE, -1, -1, -1, -1, -1, -1]),
        ..Market::default()
    };
    assert!(m.receive(&peer_said("wtb def"), &v, &c, None).unwrap());
    assert_eq!(m.quote.as_ref().map(|q| q[0].kind), Some(DEFENSE));
    assert!(m.sought);
    assert_eq!(
        m.outgoing.unwrap().text,
        format!("brb vault {}", &wts(&m.quote.unwrap(), &c)["wts ".len()..])
    );

    let (c, v) = nexus_peer([-1; 8]);
    let m = Market {
        name: "Trader".into(),
        vault: Some(vec![SPEED, SPEED, SPEED, SPEED, SPEED, SPEED, SPEED, -1]),
        ..Market::default()
    };
    let quotes = m.quotes(&v, &c, None).unwrap();
    assert!(
        quotes
            .iter()
            .any(|q| (q[0].kind, q[1].kind) == (SPEED, DEFENSE)),
        "{quotes:?}"
    );
}

#[test]
fn gear_sells_for_any_fair_potions_and_buyers_counter_with_their_own() {
    // Live: 228 of 228 bot sessions ended unsold; sellers asked one potion kind and buyers only mirrored exact quotes.
    // Live ad: "wts Verdant Bow for 1 Dexterity".
    let c = crate::world::test_content();
    let staff = 2699;
    let weak = c
        .objects
        .values()
        .find(|o| o.slot_type == 3 && o.tier == Some(3))
        .map(|o| i32::from(o.kind))
        .unwrap();
    let price = bounded_quote(&goods(SPEED, 8), &goods(staff, 1), &c).unwrap();

    // A buyer who wants the bow but carries Speed answers an ad asking for Dexterity.
    let (c, mut buyer_view) = nexus_peer([SPEED; 8]);
    buyer_view.character.class = 775;
    buyer_view.character.items[0] = weak;
    buyer_view.character.base_stats[4] = c.classes[&buyer_view.character.class].caps[4];
    let mut buyer = Market {
        name: "Buyer".into(),
        ..Market::default()
    };
    assert!(
        buyer.wanted(&buyer_view, &c, None, staff).unwrap() > 0,
        "the upgrade is wanted"
    );
    let asked = bounded_quote(&goods(DEX, 8), &goods(staff, 1), &c).unwrap()[0].clone();
    let ad = wts(&[goods(staff, 1), asked], &c);
    assert!(
        buyer
            .receive(&peer_said(&ad), &buyer_view, &c, None)
            .unwrap()
    );
    let reply = buyer.outgoing.clone().expect("a counter in own potions");
    assert_eq!(reply.text, format!("nty {}", wts(&price, &c)));

    // A seller with a spare bow, maxed in Speed, accepts that fair Speed payment.
    let (c, mut seller_view) = nexus_peer([staff, -1, -1, -1, -1, -1, -1, -1]);
    seller_view.character.base_stats[4] = c.classes[&seller_view.character.class].caps[4];
    let mut seller = Market {
        name: "Seller".into(),
        ..Market::default()
    };
    assert!(
        seller
            .receive(&peer_said(&wts(&price, &c)), &seller_view, &c, None)
            .unwrap()
    );
    assert!(seller.incoming.is_some(), "fair potions buy spare gear");
}

#[test]
fn a_buyer_fetches_saved_potions_from_its_vault_for_a_wanted_item() {
    // Live: 300 of 300 wanted ads in 46 minutes found no potions carried; they were saved in the Vault.
    let c = crate::world::test_content();
    let bow = 2699;
    let weak = c
        .objects
        .values()
        .find(|o| o.slot_type == 3 && o.tier == Some(3))
        .map(|o| i32::from(o.kind))
        .unwrap();
    let asked = bounded_quote(&goods(DEX, 8), &goods(bow, 1), &c).unwrap()[0].clone();
    let (c, mut v) = nexus_peer([-1; 8]);
    v.character.class = 775;
    v.character.items[0] = weak;
    v.character.base_stats[4] = c.classes[&v.character.class].caps[4];
    let mut buyer = Market {
        name: "Buyer".into(),
        vault: Some(vec![SPEED; 8]),
        // Live: 0 of 893 wanted ads fetched; Nexus bots hear ads while their own market session is open.
        session: Some(MarketSession {
            anchor: (1, 1),
            until: u64::MAX,
            next_move: 0,
            destination: None,
            unsold_quote: None,
            quiet: false,
        }),
        ..Market::default()
    };
    assert!(buyer.wanted(&v, &c, None, bow).unwrap() > 0);
    assert!(
        buyer
            .receive(&peer_said(&wts(&[goods(bow, 1), asked], &c)), &v, &c, None)
            .unwrap()
    );
    let offer = buyer.quote.clone().expect("a purchase paid from the Vault");
    assert_eq!((offer[0].kind, offer[1].kind), (SPEED, bow));
    assert!(buyer.sought);
    assert_eq!(
        buyer.outgoing.as_ref().unwrap().text,
        format!("brb vault {}", &wts(&offer, &c)["wts ".len()..])
    );
    assert_eq!(
        buyer.quote(&v, &c, None).unwrap(),
        Some(offer),
        "the session keeps the purchase"
    );
}

#[test]
fn a_bot_uses_potions_saved_in_any_vault_chest() {
    // Live: account 2233 kept 8 Speed in chests 1-3 and found no funds in 238 wanted ads; bots read only chest 0.
    let (c, mut v) = crate::bots::quest_tests::fixture();
    let mut chest = v.objects.remove(0);
    let mut gear = crate::bots::quest_tests::fixture().1.objects.remove(0);
    v.objects.clear();
    v.map.name = "Vault".into();
    v.map.template = Some("vault".into());
    v.character.items[4..].fill(-1);
    v.character.class = 775;
    v.character.items[0] = c
        .objects
        .values()
        .find(|o| o.slot_type == 3 && o.tier == Some(3))
        .map(|o| i32::from(o.kind))
        .unwrap();
    chest.kind = 0x504;
    chest.position = v.position;
    gear.kind = 0x504;
    gear.position = v.position;
    gear.id = 41;
    gear.contents = vec![2653; 8];
    chest.id = 42;
    chest.contents = vec![SPEED, SPEED, SPEED, -1, -1, -1, -1, -1];
    v.objects.extend([gear, chest]);
    let mut m = Market {
        quote: Some([goods(SPEED, 3), goods(2699, 1)]),
        preparing: true,
        ..Market::default()
    };
    m.observe(&v);
    // Live: the remembered multi-chest Vault failed drain validation for 11 bots and blocked the deploy.
    m.validate(v.session.account).unwrap();
    assert_eq!(m.count(&v, SPEED), 3);
    assert!(!m.vault_full());
    let grid = Grid::terrain(&v);
    let mut rng = rand::rngs::StdRng::seed_from_u64(1);
    let d = m.decide(&v, &c, None, &grid, &mut rng).unwrap().unwrap();
    assert!(
        matches!(&d.item, Some(Action::Swap { from, .. }) if from.object == 42 && from.kind == SPEED)
    );
}

#[test]
fn every_priced_item_has_a_short_name_the_parser_reads_back() {
    let c = crate::world::test_content();
    for kind in c.item_values.kinds() {
        let name = goods_text(&goods(kind, 1), &c).unwrap();
        assert_eq!(
            parse_goods(&name.to_ascii_lowercase(), &c),
            Some(goods(kind, 1)),
            "{name}"
        );
        // Untiered items have no shorter form that a source shows.
        let tiered = c.objects[&(kind as u16)].tier.is_some();
        assert!(!tiered || name.len() <= 19, "{name}");
    }
    for (kind, name) in [
        (2756, "1 para dex"),
        (0xa95, "1 moon robe"),
        (0xb08, "1 t12 staff"),
        (0xa1f, "1 att"),
        (0xa65, "1 Golden Quiver"),
    ] {
        assert_eq!(goods_text(&goods(kind, 1), &c).unwrap(), name);
    }
    for ad in ["S> Life [ 5 Def ]", "S>Life(5 Def)", "b> 5 def [life] @Bob"] {
        let life = [goods(LIFE, 1), goods(DEFENSE, 5)];
        assert_eq!(parse_quote(ad, &c), Some(life), "{ad}");
    }
}

#[test]
fn oryx_collectibles_trade_for_owner_priced_potions_under_nicknames() {
    let c = crate::world::test_content();
    let kind = |name| i32::from(c.named(name).unwrap().kind);
    let chicken = kind("Chicken Leg of Doom");
    let collectibles: BTreeSet<i32> = c
        .objects
        .keys()
        .map(|k| i32::from(*k))
        .filter(|k| crate::bots::holiday::collectible(&c, *k))
        .collect();
    let nicknamed: BTreeSet<i32> = NICKNAMES.iter().map(|(name, _)| kind(name)).collect();
    assert!(collectibles.is_subset(&nicknamed));
    assert!(fair(&[goods(chicken, 1), goods(LIFE, 3)], &c));
    assert!(!fair(&[goods(chicken, 1), goods(LIFE, 2)], &c));
    assert!(fair(&[goods(kind("Gold Medal"), 1), goods(DEFENSE, 2)], &c));
    let ad = wts(&[goods(chicken, 1), goods(LIFE, 3)], &c);
    assert_eq!(ad, "wts 1 chicken leg for 3 life");
    assert_eq!(
        parse_quote(&ad, &c),
        Some([goods(chicken, 1), goods(LIFE, 3)])
    );
    assert_eq!(
        parse_goods("usa ring", &c),
        Some(goods(kind("America Ring"), 1))
    );

    let (c, mut v) = nexus_peer([chicken, LIFE, LIFE, LIFE, -1, -1, -1, -1]);
    let m = Market::default();
    v.session.account = (1..).find(|a| (a ^ chicken) % 6 != 0).unwrap();
    assert_eq!(m.spare(&v, &c, None, chicken).unwrap(), 1, "a drop sells");
    v.session.account = (1..).find(|a| (a ^ chicken) % 6 == 0).unwrap();
    assert_eq!(
        m.spare(&v, &c, None, chicken).unwrap(),
        0,
        "a collector keeps it"
    );
    v.character.items[4] = -1;
    assert_eq!(m.wanted(&v, &c, None, chicken).unwrap(), 1);
    assert!(
        m.quotes(&v, &c, None)
            .unwrap()
            .contains(&[goods(LIFE, 3), goods(chicken, 1)]),
        "a collector bids its Life"
    );
}

#[test]
fn no_round_trip_through_any_number_of_bots_gains_value() {
    let c = crate::world::test_content();
    let quoted = |kind: &i32| c.item_values.quote_range(*kind).is_ok();
    let kinds: Vec<i32> = c.item_values.kinds().filter(quoted).collect();
    assert!(kinds.len() > 100, "every priced kind is walked");
    // best[a][b]: the most of `b` a person can get from bots per unit of `a`.
    let mut best = vec![vec![0f64; kinds.len()]; kinds.len()];
    let mut trade = |paid: usize, m: u8, sold: usize, n: u8| {
        best[paid][sold] = best[paid][sold].max(f64::from(n) / f64::from(m));
    };
    for (b, sold) in kinds.iter().enumerate().filter(|(_, k)| !withheld(&c, **k)) {
        for (a, n, m) in
            (0..kinds.len()).flat_map(|a| (1..=64u8).map(move |i| (a, i.div_ceil(8), i % 8 + 1)))
        {
            let q = [goods(*sold, n), goods(kinds[a], m)];
            if !agreeable(&q, &c) {
                continue;
            }
            trade(a, m, b, n);
            // The window also takes enough of any other potion for the asked goods.
            for (p, money) in kinds.iter().enumerate().filter(|(_, k)| money(&c, **k)) {
                let covers = |spent: &u8| {
                    let offer = std::array::from_fn(|i| (4..4 + usize::from(*spent)).contains(&i));
                    settles(
                        &c,
                        &q,
                        &offer.map(|chosen| if chosen { *money } else { -1 }),
                        &offer,
                    )
                };
                if let Some(spent) = (1..=8).find(covers) {
                    trade(p, spent, b, n);
                }
            }
        }
    }
    for via in 0..kinds.len() {
        for a in 0..kinds.len() {
            for b in 0..kinds.len() {
                best[a][b] = best[a][b].max(best[a][via] * best[via][b]);
            }
            assert!(
                best[a][a] < 1.000001,
                "{} grows {}-fold",
                c.get(kinds[a] as u16).unwrap().name,
                best[a][a]
            );
        }
    }
    let index = |kind| kinds.iter().position(|k| *k == kind).unwrap();
    assert!(best[index(DEFENSE)][index(SPEED)] > 2.9, "bots do trade");

    // Live rules let anyone buy four Speed for a Defense from one bot and sell three back to another.
    let (c, v) = nexus_peer([SPEED; 8]);
    for (asked, trades) in [(4, false), (3, true)] {
        let mut m = Market::default();
        let ad = wts(&[goods(DEFENSE, 1), goods(SPEED, asked)], &c);
        m.receive(&peer_said(&ad), &v, &c, None).unwrap();
        assert_eq!(m.incoming.is_some(), trades, "{ad}");
    }
}
