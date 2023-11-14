use super::tests::{nexus_peer, peer_said};
use super::*;
use crate::bots::adventures::Society;

const DHIDE: i32 = 2771;

/// A seated trader who sees the person "Peer" from `away` tiles off.
fn trader(account: i32, away: f32, carried: i32, stored: i32) -> (Content, PlayerView, Market) {
    let (c, mut v) = nexus_peer([carried, -1, -1, -1, -1, -1, -1, -1]);
    v.session.account = account;
    v.objects[0].position.x += away;
    v.player_markers = vec![crate::world::view::PlayerMarker {
        id: 9,
        account: 2,
        name: "Peer".into(),
        position: v.objects[0].position,
    }];
    let mut vault = vec![-1; 8];
    vault[0] = stored;
    let market = Market {
        name: format!("T{account}"),
        seat: Some(tile(v.position)),
        people: [9].into(),
        vault: Some(vault),
        ..Market::default()
    };
    (c, v, market)
}
/// Everyone hears `line`, then has `seconds` to act on it.
fn hear(
    crowd: &mut [(Content, PlayerView, Market)],
    society: &mut Society,
    line: &str,
    seconds: u64,
) {
    for (c, v, market) in &mut *crowd {
        market.receive(&peer_said(line), v, c, None).unwrap();
        assert!(market.outgoing.is_none(), "nobody answers at once");
    }
    wait(crowd, society, seconds);
}
fn wait(crowd: &mut [(Content, PlayerView, Market)], society: &mut Society, seconds: u64) {
    for _ in 0..seconds * 5 {
        for (c, v, market) in &mut *crowd {
            v.elapsed_ms += 200;
            market.take_turn(society, v, c, None).unwrap();
        }
    }
}
fn told(crowd: &[(Content, PlayerView, Market)]) -> Vec<Option<&str>> {
    crowd
        .iter()
        .map(|(.., market)| market.outgoing.as_ref().map(|m| m.text.as_str()))
        .collect()
}

#[test]
fn one_bot_takes_up_a_persons_offer_and_the_next_only_when_it_drops_out() {
    let mut society = Society::default();
    let mut crowd = [
        trader(11, 1., -1, DHIDE),
        trader(12, 6., DHIDE, -1),
        trader(13, 3., -1, DHIDE),
        trader(14, 0., -1, -1),
    ];
    hear(&mut crowd, &mut society, "wtb dhide for 1 spd", 10);
    assert_eq!(
        told(&crowd),
        [None, Some("deal 1 dhide for 1 spd"), None, None],
        "whoever carries it goes before nearer bots that must fetch it"
    );
    assert!(crowd[1].2.incoming.is_some(), "the trade window follows");

    let agreed = |society: &Society, now| {
        let deal = society.deal_with("Peer", now).unwrap();
        (deal.dealer.clone(), deal.terms.clone())
    };
    let terms = Some(["1 dhide", "1 spd"].map(str::to_owned));
    let now = crowd[1].1.elapsed_ms;
    assert_eq!(agreed(&society, now), ("T12".into(), terms.clone()));

    crowd[1].2.excuse_window();
    crowd[1].2.incoming = None;
    wait(&mut crowd, &mut society, 5);
    assert_eq!(
        told(&crowd),
        [Some("brb vault 1 dhide for 1 spd"), Some(SORRY), None, None],
        "the nearest of the others steps in, alone"
    );
    let now = crowd[0].1.elapsed_ms;
    assert_eq!(agreed(&society, now), ("T11".into(), terms));
    crowd[0].2.errand = None;
    wait(&mut crowd, &mut society, 1);
    assert_eq!(agreed(&society, now).1, None, "nothing is agreed any more");
}

#[test]
fn a_new_offer_replaces_the_old_one_and_a_met_offer_is_left_alone() {
    let mut society = Society::default();
    let mut crowd = [trader(11, 1., -1, DHIDE), trader(12, 2., -1, DHIDE)];
    hear(&mut crowd, &mut society, "wtb dhide for 1 spd", 5);
    assert!(crowd[0].2.errand.is_some() && crowd[1].2.outgoing.is_none());
    society.close_deal(2, crowd[0].1.elapsed_ms + 60_000);
    wait(&mut crowd, &mut society, 50);
    assert!(crowd[1].2.outgoing.is_none(), "the offer was met");

    let (.., first) = &mut crowd[0];
    first.outgoing = None;
    hear(&mut crowd, &mut society, "wtb ? for 1 def", 5);
    assert_eq!(told(&crowd), [Some("ask 1 def"), None]);
    let first = &crowd[0].2;
    assert!(first.errand.is_none(), "the dhide is no longer wanted");
}

#[test]
fn an_offer_without_an_item_is_asked_about_and_one_with_an_item_is_not() {
    for (line, answer) in [
        ("wtb ? for 1 spd", "ask 1 spd"),
        ("wtb dhide for 1 spd", "deal 1 dhide for 1 spd"),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., DHIDE, -1), trader(12, 2., DHIDE, -1)];
        hear(&mut crowd, &mut society, line, 10);
        assert_eq!(told(&crowd), [Some(answer), None]);
    }
}

#[test]
fn an_offer_for_any_pot_is_met_with_a_fair_potion_the_bot_has() {
    const DEX: i32 = 0xa4c;
    const LIFE: i32 = 0xae9;
    let mut society = Society::default();
    let mut crowd = [trader(11, 1., LIFE, -1), trader(12, 2., DEX, -1)];
    crowd[1].1.character.items[5] = DEX;
    let line = "wts dsoul for any pot";
    hear(&mut crowd, &mut society, line, 10);
    assert_eq!(
        told(&crowd),
        [None, Some("deal 1 dex for 1 dsoul")],
        "a Life is far too much"
    );
}

#[test]
fn a_fetched_item_opens_the_trade_and_a_missing_one_is_apologized_for() {
    for found in [true, false] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., -1, DHIDE)];
        hear(&mut crowd, &mut society, "wtb dhide for 1 spd", 5);
        let [(c, v, market)] = &mut crowd;
        assert!(market.errand.is_some());
        market.outgoing = None;
        market.vault = Some(vec![-1; 8]);
        if found {
            v.character.items[4] = DHIDE;
        }
        assert_eq!(market.errand_current(v, c, None).unwrap(), found);
        market.nexus_errand(v, &Grid::terrain(v));
        assert_eq!(market.incoming.is_some(), found);
        let apology = Message {
            text: SORRY.into(),
            channel: Channel::Tell("Peer".into()),
        };
        assert_eq!(market.outgoing, (!found).then_some(apology));
        market.take_turn(&mut society, v, c, None).unwrap();
        let holder = society.deal_with("Peer", v.elapsed_ms).map(|deal| deal.bot);
        assert_eq!(holder, found.then_some(11));
    }
}

#[test]
fn a_person_who_closed_a_window_can_ask_again_at_once_but_a_bot_waits() {
    for person in [true, false] {
        let (_, v, mut market) = trader(11, 1., DHIDE, -1);
        if !person {
            market.people.clear();
        }
        market.end_incoming(&v);
        market.incoming_request("Peer".into(), &v);
        assert_eq!(market.incoming.is_some(), person);
    }
}

const MAGUS: i32 = 0xa94;
const MOON_ROBE: i32 = 0xa95;

/// The line Daniel typed twelve times on Dec 28 2026; 33 bots heard only its first robe and said nothing.
const ROBE: &str = "buy t10 or t11 robe 1 spd";

#[test]
fn an_offer_that_is_too_low_gets_the_price_and_a_yes_to_it_the_goods() {
    for (stored, answer) in [
        (MAGUS, Some("nty wts 1 magus for 2 spd")),
        (MOON_ROBE, Some("nty wts 1 moon robe for 3 spd")),
        (DHIDE, None),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., -1, stored)];
        hear(&mut crowd, &mut society, ROBE, 5);
        assert_eq!(told(&crowd), [answer]);
        let [(c, v, market)] = &mut crowd;
        assert!(market.errand.is_none(), "nothing is agreed yet");
        // Before the repair the bot was off to a Realm four seconds after naming its price.
        let seat = market.seat.take();
        assert_eq!(market.awaits_answer(v), answer.is_some());
        market.outgoing = None;
        v.elapsed_ms += 20_000;
        assert!(!market.awaits_answer(v), "but not for ever");
        market.seat = seat;
        let yes = if stored == MAGUS { "k 2 spd" } else { "k deal" };
        market.receive(&peer_said(yes), v, c, None).unwrap();
        wait(&mut crowd, &mut society, 5);
        let taken = answer.map(|line| line.replace("nty wts", "brb vault"));
        assert_eq!(told(&crowd), [taken.as_deref()]);
        assert_eq!(crowd[0].2.errand.is_some(), answer.is_some());
    }
}

#[test]
fn a_fair_offer_for_either_of_two_items_is_met_with_the_one_the_bot_has() {
    let line = "buy t10 or t11 robe 3 spd";
    for (stored, answer) in [
        (MOON_ROBE, Some("brb vault 1 moon robe for 3 spd")),
        (-1, None),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., -1, stored)];
        hear(&mut crowd, &mut society, line, 5);
        assert_eq!(told(&crowd), [answer]);
    }
    let (c, ..) = trader(1, 1., -1, -1);
    let read = |line| alternatives(line, &c);
    for (line, both) in [
        (ROBE, ["buy t10 robe 1 spd", "buy t11 robe 1 spd"]),
        (
            "wtb t10 robe or dhide for 1 spd",
            ["wtb t10 robe for 1 spd", "wtb dhide for 1 spd"],
        ),
        (
            "wts dhide for 1 spd or 1 dex",
            ["wts dhide for 1 spd", "wts dhide for 1 dex"],
        ),
    ] {
        assert_eq!(read(line), Some(both.map(str::to_owned).to_vec()), "{line}");
    }
    assert_eq!(read("t10 or t11"), None);
    assert_eq!(read("wtb dhide or something for 1 spd"), None);
}

#[test]
fn a_near_match_is_offered_when_nobody_has_the_very_thing_and_repeats_do_not_restart_the_wait() {
    const MASTER_ROBE: i32 = 0xa60;
    let near = Some("no: no t10, got t9 robe for 1 spd");
    for (other, answers) in [
        (-1, [near, None]),
        (MAGUS, [None, Some("nty wts 1 magus for 2 spd")]),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., MASTER_ROBE, -1), trader(12, 6., -1, other)];
        // He typed it every two or three seconds.
        for repeat in 0..5 {
            for (c, v, market) in &mut crowd {
                market.receive(&peer_said(ROBE), v, c, None).unwrap();
            }
            wait(&mut crowd, &mut society, 2);
            let (_, v, first) = &mut crowd[0];
            let seat = first.seat.take();
            // In the client it left for a Realm before its turn came.
            assert!(repeat > 0 || first.awaits_answer(v));
            first.seat = seat;
        }
        assert_eq!(
            told(&crowd),
            answers,
            "one answer, though it was said five times"
        );
        for (.., market) in &mut crowd {
            market.outgoing = None;
        }
        hear(&mut crowd, &mut society, ROBE, 1);
        assert_eq!(told(&crowd), [None, None], "it was answered just now");
        hear(&mut crowd, &mut society, "ok", 5);
        let agreed = crowd
            .iter()
            .find(|(.., m)| m.promised() == Some(2))
            .unwrap();
        let terms = if other == MAGUS {
            "brb vault 1 magus for 2 spd"
        } else {
            "deal 1 master robe for 1 spd"
        };
        assert_eq!(agreed.2.outgoing.as_ref().unwrap().text, terms);
    }
}

#[test]
fn over_limit_choices_are_rejected_before_any_partial_deal() {
    let (c, v, mut market) = trader(11, 1., MAGUS, -1);
    for text in [
        "wtb magus or dhide or hippo or hydra or dsoul for 2 spd",
        "wtb magus or dhide for 2 spd or 2 dex or 1 att",
        &"or ".repeat(40),
    ] {
        assert!(too_many_choices(text));
        assert_eq!(alternatives(text, &c), None);
        assert!(market.receive(&peer_said(text), &v, &c, None).unwrap());
        assert!(market.called.0.is_none());
    }
    assert_eq!(
        alternatives("wtb magus or dhide for 2 spd or 1 att", &c)
            .unwrap()
            .len(),
        4
    );
    assert_eq!(alternatives(ROBE, &c).unwrap().len(), 2);
}

/// Someone writes to one bot alone, from `away` tiles off and out of sight.
fn written(line: &str, away: f32, carried: i32, stored: i32) -> [(Content, PlayerView, Market); 1] {
    let (c, mut v, mut market) = trader(11, away, carried, stored);
    v.objects.clear();
    let packet = text_packet("Peer", -1, "T11", line);
    assert!(market.receive(&packet, &v, &c, None).unwrap());
    [(c, v, market)]
}

#[test]
fn a_private_offer_from_across_the_nexus_is_weighed_like_any_other() {
    for (line, carried, stored, answer) in [
        ("wtb magus for 2 spd", MAGUS, -1, "deal 1 magus for 2 spd"),
        (
            "wtb magus for 2 spd",
            -1,
            MAGUS,
            "brb vault 1 magus for 2 spd",
        ),
        (
            "wtb magus for 1 spd",
            -1,
            MAGUS,
            "nty wts 1 magus for 2 spd",
        ),
        ("wtb magus for 2 spd", DHIDE, -1, "no: "),
    ] {
        let mut crowd = written(line, 30., carried, stored);
        let mut society = Society::default();
        wait(&mut crowd, &mut society, 5);
        let said = told(&crowd)[0].expect("a private message is answered");
        assert!(said.starts_with(answer), "{line}: {said}");
        let [(c, v, market)] = &mut crowd;
        assert_eq!(market.promised() == Some(2), !answer.starts_with('n'));
        let message = market.outgoing.clone().unwrap();
        assert_eq!(message.channel, Channel::Tell("Peer".into()));
        assert!(market.message_current(&message, v, c, None).unwrap());
        if carried == MAGUS {
            let grid = Grid::terrain(v);
            let walk = market.nexus_errand(v, &grid).unwrap();
            assert!(walk.journey.is_none() && market.incoming.is_none());
            v.player_markers[0].position = v.position;
            market.nexus_errand(v, &grid);
            assert!(market.incoming.is_some(), "the window opens beside them");
        }
    }
}

#[test]
fn when_nobody_deals_one_bot_sometimes_says_the_true_reason() {
    let mut rng = rand::rngs::StdRng::seed_from_u64(3);
    let mut said = BTreeSet::new();
    for _ in 0..60 {
        let mut society = Society::default();
        let mut crowd = [
            trader(11, 1., -1, -1),
            trader(12, 6., -1, DHIDE),
            trader(13, 3., -1, -1),
        ];
        hear(&mut crowd, &mut society, "wtb magus for 2 spd", 10);
        assert_eq!(told(&crowd), [None, None, None]);
        let now = crowd[0].1.elapsed_ms;
        let lines: Vec<_> = [11, 12, 13]
            .into_iter()
            .filter_map(|bot| society.refusals.speak(bot, now, &mut rng))
            .collect();
        assert!(lines.len() <= 1, "{lines:?}");
        said.insert(lines.first().cloned());
    }
    assert!(said.remove(&None), "silence is normal");
    let known = ["dont got magus", "no magus sry", "i got no magus"];
    assert_eq!(said, known.map(|l| Some(l.to_owned())).into());
}

#[test]
fn ads_in_one_breath_name_both_sides_in_every_spelling() {
    let (c, ..) = trader(1, 1., -1, -1);
    let read = |line: &str| parse_quote(line, &c);
    let swap = Some([goods("3 dex", &c), goods("1 def", &c)]);
    // Live, Dec 28 2026: typed 13 times to traders, one of whom had just asked for exactly this.
    for line in [
        "s>3 dex b>1def",
        "S>3DEX B>1DEF",
        "s> 3 dex, b> def",
        "b>1def s>3dex",
        "selling 3 dex pots buying 1 def pot",
        "wtb def sell 3 dexs",
        "sell 3dex for 1def",
    ] {
        assert_eq!(read(line), swap, "{line}");
    }
    for line in [
        "s>3 dex b>",
        "s>3 dex b>3 dex",
        "s>b>1def",
        "sell 3dex to buy stuff",
    ] {
        assert_eq!(read(line), None, "{line}");
    }
    assert_eq!(goods("1 health potion", &c), goods("health potion", &c));
}
fn goods(text: &str, c: &Content) -> Goods {
    parse_goods(text, c).unwrap()
}

#[test]
fn several_offers_at_once_each_get_one_bot_even_out_of_earshot_of_the_next() {
    let mut society = Society::default();
    let mut crowd = [
        trader(11, 1., DHIDE, -1),
        trader(12, 2., MAGUS, -1),
        trader(13, 3., DHIDE, -1),
    ];
    for (c, v, market) in &mut crowd {
        market
            .receive(&peer_said("wtb dhide for 1 spd"), v, c, None)
            .unwrap();
    }
    wait(&mut crowd[..1], &mut society, 1);
    assert_eq!(told(&crowd[..1]), [Some("deal 1 dhide for 1 spd")]);
    // The third is too far away for this one, which used to free the first offer for it.
    for (c, v, market) in &mut crowd[..2] {
        market
            .receive(&peer_said("b>magus 1 spd"), v, c, None)
            .unwrap();
    }
    wait(&mut crowd[1..2], &mut society, 1);
    wait(&mut crowd[2..], &mut society, 5);
    assert_eq!(told(&crowd)[2], None);
    let [(c, v, first), ..] = &mut crowd;
    first.outgoing = None;
    first
        .receive(&peer_said("wtb 1 dhide 1 spd"), v, c, None)
        .unwrap();
    wait(&mut crowd, &mut society, 5);
    assert_eq!(told(&crowd)[2], None, "the same offer in other words");
}

#[test]
fn whoever_advertised_without_a_price_names_one_when_asked_and_a_yes_closes_the_deal() {
    let ad = |m: &mut Market, kind, at| {
        let speed = Goods {
            kind: SPEED,
            quantity: 1,
        };
        m.last_queued_ad = Some(([Goods { kind, quantity: 1 }, speed], at));
    };
    for (question, asked) in [
        ("how much?", 1),
        ("price?", 1),
        ("for??", 1),
        ("how much for dhide", 0),
        ("hm for the t9 leather armor?", 0),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., DHIDE, -1), trader(12, 6., MAGUS, -1)];
        for (_, v, _) in &mut crowd {
            v.elapsed_ms = 100_000;
        }
        ad(&mut crowd[0].2, DHIDE, 80_000);
        ad(&mut crowd[1].2, MAGUS, 97_000);
        hear(&mut crowd, &mut society, question, 10);
        let said = told(&crowd);
        let line = said[asked]
            .unwrap_or_else(|| panic!("{question}: {said:?}"))
            .to_owned();
        assert_eq!(said[1 - asked], None, "{question}: one bot answers");
        let item = ["dhide", "magus"][asked];
        assert!(line.starts_with(&format!("price 1 {item} for ")), "{line}");
        crowd[asked].2.outgoing = None;
        hear(&mut crowd, &mut society, "k", 5);
        let deal = line.replace("price", "deal");
        assert_eq!(told(&crowd)[asked], Some(deal.as_str()), "{question}");
        assert!(crowd[asked].2.incoming.is_some(), "the window opens");
    }
    let (c, ..) = trader(1, 1., -1, -1);
    for talk in [
        "how much is dhide",
        "hm",
        "for real",
        "how much longer",
        "priceless",
    ] {
        assert_eq!(price_question(talk, &c), None, "{talk}");
    }
}

/// Daniel's robe offer in the other words players used for it.
#[test]
fn a_robe_is_understood_by_tier_name_and_nickname() {
    for line in [
        "b> t10 robe 1 spd",
        "B>ROBE T10 (1SPD)",
        "buying magus with 1 spd @Peer",
        "wtb robe of the shadow magus for 1 speed!!",
        "buying t10 robe and dsphere 1 spd each",
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., -1, MAGUS)];
        hear(&mut crowd, &mut society, line, 5);
        assert_eq!(told(&crowd), [Some("nty wts 1 magus for 2 spd")], "{line}");
        crowd[0].2.outgoing = None;
        hear(&mut crowd, &mut society, "k 2 spd", 5);
        assert_eq!(
            told(&crowd),
            [Some("brb vault 1 magus for 2 spd")],
            "{line}"
        );
    }
}

/// Two traders advertise; Peer answers one of the ads the way people talk.
#[test]
fn an_ad_is_taken_up_in_ordinary_words() {
    let two = Goods {
        kind: SPEED,
        quantity: 2,
    };
    for (line, expected) in [
        ("ill take it", "deal 1 magus for 2 spd"),
        ("ill take it for 2", "deal 1 magus for 2 spd"),
        ("deal", "deal 1 magus for 2 spd"),
        ("k ill buy ur robe", ""),
        ("ill buy the magus", "deal 1 magus for 2 spd"),
        ("i got 2 spd", "deal 1 magus for 2 spd"),
        ("ill give u 2 spd for magus", "deal 1 magus for 2 spd"),
        // The honest no: a price of its own, not a shrug.
        ("ill give u 1 spd for magus", "nty wts 1 magus for 2 spd"),
        ("i got 2 def", ""),
        ("ill take a break", ""),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., DHIDE, -1), trader(12, 6., MAGUS, -1)];
        for (_, v, _) in &mut crowd {
            v.elapsed_ms = 100_000;
        }
        let ad = |kind, at| {
            let speed = Goods {
                kind: SPEED,
                quantity: 1,
            };
            Some(([Goods { kind, quantity: 1 }, speed], at))
        };
        crowd[0].2.last_queued_ad = ad(DHIDE, 80_000);
        crowd[1].2.last_queued_ad = ad(MAGUS, 97_000);
        crowd[1].2.last_queued_ad.as_mut().unwrap().0[1] = two.clone();
        hear(&mut crowd, &mut society, line, 10);
        let said = told(&crowd);
        assert_eq!(said[0], None, "{line}");
        assert_eq!(said[1].unwrap_or_default(), expected, "{line}");
        assert_eq!(crowd[1].2.incoming.is_some(), expected.starts_with("deal"));
    }
}

#[test]
fn someone_can_pick_any_item_from_a_list_and_a_window_without_a_word_gets_the_first() {
    const RED_AGENT: i32 = 2649;
    let speed = Goods {
        kind: SPEED,
        quantity: 1,
    };
    for (line, item) in [
        ("red agent", "red agent"),
        ("the t4 cloak", "red agent"),
        ("ill take the red agent", "red agent"),
        ("ill take the dhide", "dhide"),
        ("ill take it", "dhide"),
    ] {
        let mut crowd = [trader(11, 1., DHIDE, -1)];
        let (c, v, market) = &mut crowd[0];
        v.elapsed_ms = 100_000;
        v.character.items[5] = RED_AGENT;
        let offer = [goods("dhide", c), speed.clone()];
        market.quote = Some(offer.clone());
        market.last_queued_ad = Some((offer.clone(), 97_000));
        assert_eq!(market.also(v, c, None).unwrap(), [goods("red agent", c)]);
        let mut silent = market.clone();
        silent.incoming_request("Peer".into(), v);
        assert_eq!(silent.incoming.unwrap().quote, Some(offer));
        hear(&mut crowd, &mut Society::default(), line, 5);
        let deal = format!("deal 1 {item} for 1 spd");
        assert_eq!(told(&crowd), [Some(deal.as_str())], "{line}");
        let window = crowd[0].2.incoming.as_ref().unwrap();
        assert_eq!(window.quote.as_ref().unwrap()[0], goods(item, &crowd[0].0));
    }
}

#[test]
fn a_repeated_offer_is_answered_once_a_minute_unless_the_answer_changes() {
    let mut society = Society::default();
    let mut crowd = [trader(11, 1., -1, MOON_ROBE)];
    let mut heard = |crowd: &mut [(Content, PlayerView, Market); 1], line, seconds| {
        hear(crowd, &mut society, line, seconds);
        crowd[0].2.outgoing.take().map(|m| m.text)
    };
    let price = Some("nty wts 1 moon robe for 3 spd".to_owned());
    assert_eq!(heard(&mut crowd, ROBE, 12), price);
    for seconds in [10, 12, 16] {
        assert_eq!(
            heard(&mut crowd, ROBE, seconds),
            None,
            "they know the price"
        );
    }
    let cheaper = Some("nty wts 1 magus for 2 spd".to_owned());
    crowd[0].1.character.items[4] = MAGUS;
    assert_eq!(heard(&mut crowd, ROBE, 6), cheaper, "it has a t10 now");
    let other = heard(&mut crowd, "buy t11 robe 1 spd", 6);
    assert_eq!(other, price, "another offer gets its own answer");
    assert_eq!(heard(&mut crowd, ROBE, 60), None);
    assert_eq!(heard(&mut crowd, ROBE, 6), cheaper, "a minute later");

    let mut crowd = [trader(12, 1., -1, MAGUS)];
    assert_eq!(heard(&mut crowd, "wtb t10 robe for 1 spd", 45), cheaper);
    assert_eq!(heard(&mut crowd, "wtb t10 robe for 1 spd", 5), None);
    let seat = crowd[0].2.seat.take();
    assert!(crowd[0].2.awaits_answer(&crowd[0].1), "it stays for them");
    crowd[0].2.seat = seat;
    assert_eq!(heard(&mut crowd, "lol", 20), None);
    let fetch = Some("brb vault 1 magus for 2 spd".to_owned());
    assert_eq!(
        heard(&mut crowd, "k 2 spd", 5),
        fetch,
        "the price still stands"
    );
}

#[test]
fn a_closed_window_comes_back_when_the_offer_is_repeated_later_but_not_at_once() {
    let mut society = Society::default();
    let mut crowd = [trader(11, 1., DHIDE, -1)];
    let line = "wtb dhide for 1 spd";
    hear(&mut crowd, &mut society, line, 6);
    assert!(crowd[0].2.incoming.is_some());
    (crowd[0].2.incoming, crowd[0].2.outgoing) = (None, None);
    hear(&mut crowd, &mut society, line, 14);
    assert!(crowd[0].2.incoming.is_none(), "they just closed it");
    hear(&mut crowd, &mut society, line, 6);
    assert!(crowd[0].2.incoming.is_some());
}

#[test]
fn half_the_bots_haggle_aloud_once_and_all_answer_people_in_private() {
    let mut society = Society::default();
    let (c, mut v, mut market) = trader(11, 1., DHIDE, -1);
    market.seat = None;
    market.people.clear();
    let ad = peer_said("wtb dhide");
    let channel = |market: &Market, v: &PlayerView| {
        let mut market = market.clone();
        market.receive(&ad, v, &c, None).unwrap();
        market.outgoing.expect("its own terms").channel
    };
    let told = Channel::Tell("Peer".into());
    assert_eq!(channel(&market, &v), told, "the server just started");
    v.elapsed_ms = 60_000;
    let mut quiet = market.clone();
    quiet.name = "T12".into();
    assert_eq!(channel(&quiet, &v), told, "this one only writes");
    market.receive(&ad, &v, &c, None).unwrap();
    let counter = market.outgoing.clone().expect("its own terms");
    assert_eq!(counter.channel, Channel::Local);
    assert!(market.message_current(&counter, &v, &c, None).unwrap());
    assert!(market.advertised(&v).is_none(), "not yet said");
    v.objects[0].position.x += 15.;
    assert!(!market.message_current(&counter, &v, &c, None).unwrap());
    v.objects[0].position.x -= 15.;
    market.said_reply(&counter, v.elapsed_ms);
    let price = market.advertised(&v).expect("a price said aloud").0.clone();
    // Client, Dec 30 2026: "buying dhide" got "NO THX DHIDE FOR 1 SPD", with nothing to refuse.
    assert_eq!(counter.text, format!("offer {}", terms(&price, &c)));

    market.outgoing = None;
    v.elapsed_ms += 30_000;
    market.receive(&ad, &v, &c, None).unwrap();
    let again = market.outgoing.take().expect("the buyer still hears it");
    assert_eq!(again.channel, told, "once aloud");

    let mut crowd = [trader(11, 1., DHIDE, -1)];
    hear(&mut crowd, &mut society, "wtb dhide", 10);
    let private = crowd[0].2.outgoing.as_ref().expect("a person is answered");
    assert_eq!(private.channel, told);
}
fn terms(q: &[Goods; 2], c: &Content) -> String {
    let [give, want] = q.each_ref().map(|g| goods_text(g, c).unwrap());
    format!("{give} for {want}")
}

#[test]
fn a_person_can_take_a_price_the_bots_said_to_each_other() {
    let price = |quantity| Goods {
        kind: SPEED,
        quantity,
    };
    let quote = || {
        let dhide = Goods {
            kind: DHIDE,
            quantity: 1,
        };
        [dhide, price(1)]
    };
    for (line, deal) in [
        ("ill take it", true),
        ("I'll take it for 1 spd!", true),
        ("ok ill take that for 1", true),
        ("take it", false),
        ("ill take a break", false),
    ] {
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., DHIDE, -1), trader(12, 1., DHIDE, -1)];
        for (_, v, _) in &mut crowd {
            v.elapsed_ms = 100_000;
        }
        crowd[1].2.last_queued_ad = Some((quote(), 95_000));
        hear(&mut crowd, &mut society, line, 10);
        let answer = deal.then_some("deal 1 dhide for 1 spd");
        assert_eq!(told(&crowd), [None, answer], "{line}");
    }

    // Client run, Dec 30 2026: the bot whose "buying dhide" the seller had answered took "ill take it" for itself.
    let bought = || {
        let [dhide, speed] = quote();
        [speed, dhide]
    };
    for (line, sold, asked) in [
        ("ill take it", true, None),
        ("ill take it", false, None),
        ("i got a dhide", false, Some("deal 1 spd for 1 dhide")),
    ] {
        let mut crowd = [trader(11, 1., SPEED, -1), trader(12, 1., DHIDE, -1)];
        for (_, v, _) in &mut crowd {
            v.elapsed_ms = 100_000;
            v.character.items[2] = -1;
        }
        crowd[0].2.last_queued_ad = Some((bought(), 99_000));
        crowd[1].2.last_queued_ad = sold.then(|| (quote(), 95_000));
        hear(&mut crowd, &mut Society::default(), line, 10);
        let seller = sold.then_some("deal 1 dhide for 1 spd");
        assert_eq!(told(&crowd), [asked, seller], "{line}");
    }

    let mut society = Society::default();
    let mut crowd = [trader(12, 1., DHIDE, -1)];
    let (_, v, market) = &mut crowd[0];
    market.last_queued_ad = Some((quote(), v.elapsed_ms));
    market.incoming = Some(Incoming::outbound(v, 7, 3, "Other".into(), quote()));
    hear(&mut crowd, &mut society, "ill take it", 10);
    assert_eq!(told(&crowd), [Some("no: sry already trading")]);
}

#[test]
fn a_second_ask_after_a_busy_bots_no_goes_to_a_free_one() {
    let mut results = vec![];
    // The free one advertised so long ago in the last case that they ask again before its first turn.
    for (start, ago, wait) in [(100_000, 3000, 5), (106_000, 3000, 5), (100_000, 45_000, 2)] {
        let quote = || {
            let one = |kind| Goods { kind, quantity: 1 };
            [one(DHIDE), one(SPEED)]
        };
        let mut society = Society::default();
        let mut crowd = [trader(11, 1., DHIDE, -1), trader(12, 1., DHIDE, -1)];
        for (_, v, market) in &mut crowd {
            v.elapsed_ms = start;
            market.last_queued_ad = Some((quote(), start - 1000));
        }
        crowd[1].2.last_queued_ad = Some((quote(), start - ago));
        let (_, v, market) = &mut crowd[0];
        market.incoming = Some(Incoming::outbound(v, 7, 3, "Other".into(), quote()));
        hear(&mut crowd, &mut society, "ill take it", wait);
        assert_eq!(told(&crowd), [Some("no: sry already trading"), None]);
        crowd[0].2.outgoing = None;
        crowd[0].2.last_queued_ad = None;
        crowd[0].2.incoming = None;
        hear(&mut crowd, &mut society, "ill take it", 40);
        results.push(told(&crowd)[1].map(str::to_owned));
    }
    let deal = Some("deal 1 dhide for 1 spd".to_owned());
    assert_eq!(results, [deal.clone(), deal.clone(), deal]);
}

/// Client, Dec 30 2026: "DONT GOT MAGUS" from the next bot while the seller was handing the robe over.
#[test]
fn nobody_else_steps_in_while_someone_repeats_an_offer() {
    let mut society = Society::default();
    let mut crowd = [trader(11, 1., -1, MOON_ROBE), trader(12, 6., -1, MOON_ROBE)];
    // The second one hears it only once the first has named its price.
    hear(&mut crowd[..1], &mut society, ROBE, 5);
    assert!(crowd[0].2.outgoing.take().is_some());
    crowd[1].1.elapsed_ms = crowd[0].1.elapsed_ms;
    for repeat in 0..12 {
        hear(&mut crowd, &mut society, ROBE, 10);
        crowd[0].2.outgoing = None;
        assert_eq!(told(&crowd)[1], None, "after {repeat} repeats");
    }
}

/// In the client, Dec 30 2026: a bot in a trade was about to say so, and its thanks for that trade took the line's place.
#[test]
fn what_a_bot_owes_a_person_is_said_whatever_its_own_trade_does_meanwhile() {
    let [dhide, speed] = [(DHIDE, 1), (SPEED, 1)].map(|(kind, quantity)| Goods { kind, quantity });
    let q = [dhide, speed.clone()];
    let witness = crate::store::TradeWitness {
        transaction: "a".repeat(32),
        writes: vec![],
    };
    let bot = (8, 3, "Other".to_owned());
    for kind in [
        ReplyKind::No("sry already trading".into()),
        ReplyKind::Ask(speed),
        ReplyKind::Price(q.clone()),
        ReplyKind::Terms(q.clone()),
        ReplyKind::Counter(q.clone()),
        ReplyKind::Deal(q.clone()),
        ReplyKind::Fetch(q.clone()),
    ] {
        let (c, mut v, mut market) = trader(12, 1., DHIDE, -1);
        market.quote = Some(q.clone());
        match kind {
            ReplyKind::Deal(_) => {
                market.incoming = Some(Incoming::outbound(&v, 9, 2, "Peer".into(), q.clone()))
            }
            ReplyKind::Fetch(_) => market.begin_errand(&v, 2, q.clone()),
            _ => {}
        }
        market
            .respond(&v, (9, 2, "Peer".into()), kind.clone(), &c)
            .unwrap();
        let owed = market.outgoing.clone().unwrap();
        // Its trade with the other bot goes through.
        v.character.inventory_revision += 1;
        market.settled();
        let thanks = ReplyKind::Thanks(witness.clone());
        market.respond(&v, bot.clone(), thanks, &c).unwrap();
        assert_eq!(market.outgoing.as_ref(), Some(&owed), "{kind:?}");
        let current = market.message_current(&owed, &v, &c, None).unwrap();
        assert!(current, "{kind:?} still holds");
        v.character.items[4..].fill(-1);
        let goods = !matches!(kind, ReplyKind::No(_) | ReplyKind::Ask(_));
        if goods && market.promised().is_none() {
            let current = market.message_current(&owed, &v, &c, None).unwrap();
            assert!(!current, "{kind:?} without the dhide");
        }
    }

    // The other way round the person comes first.
    let (c, v, market) = trader(12, 1., DHIDE, -1);
    let mut crowd = [(c, v, market)];
    let mut society = Society::default();
    let (c, v, market) = &mut crowd[0];
    market
        .respond(v, bot, ReplyKind::Thanks(witness), c)
        .unwrap();
    market
        .receive(&peer_said("wtb dhide for 1 spd"), v, c, None)
        .unwrap();
    wait(&mut crowd, &mut society, 5);
    assert_eq!(told(&crowd), [Some("deal 1 dhide for 1 spd")]);
}
