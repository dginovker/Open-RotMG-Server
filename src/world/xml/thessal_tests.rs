use super::*;
use rand::SeedableRng;

const WOUNDED: u16 = 0x1704;
const CORAL_GIFT: u16 = 0x1705;
const CORAL_JUICE: i32 = 0xc12;
const QUESTION: &str = "Is King Alexander alive?";
const THANKS: &str = "Thank you kind sailor.";
const RAGE: &str = "You speak LIES!!!";

fn advance(w: &mut World, ms: u64) -> Result<()> {
    for _ in 0..ms / 50 {
        w.now += 50;
        w.xml_step()?;
    }
    Ok(())
}

fn said(inbox: &mut mpsc::Receiver<Packet>, actor: i32, text: &str) -> Result<bool> {
    while let Ok(p) = inbox.try_recv() {
        if p.id == wire::TEXT {
            let mut r = wire::Reader::new(&p.body);
            r.utf()?;
            if r.i32()? == actor {
                r.i32()?;
                r.u8()?;
                r.utf()?;
                if r.utf()? == text {
                    return Ok(true);
                }
            }
        }
    }
    Ok(false)
}

fn dying_thessal() -> Result<(Directory, i32, i32, mpsc::Receiver<Packet>)> {
    let mut d = Directory::fixture(Arc::new(crate::world::test_content()), 2, 1, None, 1)?;
    let map = crate::dungeon::generate_selected(&d.content, "ocean-trench", 12351)?;
    let mut w = World::in_domain(d.content.clone(), Arc::new(map), WorldDomain::NonRealm)?;
    w.set_test_template("ocean-trench");
    w.return_route = Some(DungeonReturn::Random);
    let boss = w
        .entities
        .of_kind(crate::dungeon::trench::THESSAL)
        .next()
        .unwrap();
    let (boss, corpse, hp) = (boss.id, boss.pos, boss.hp);
    // Actor seed 37 takes the recovered 4% death hook without changing its probability.
    w.prepared_seed = Some(37 ^ boss as u64);

    let mut ch = Character::fresh(w.content.get(crate::content::WIZARD)?)?;
    ch.id = 1;
    ch.account = 1;
    ch.name = "Sailor".into();
    let (packets, mut inbox) = mpsc::channel(1024);
    let (lost, _) = tokio::sync::watch::channel(None);
    let player = w.enter(ch, Some(Output { packets, lost }))?;
    w.players.get_mut(&player).unwrap().pos = Pos {
        x: corpse.x + 2.,
        y: corpse.y,
    };
    assert_eq!(w.damage_enemy(player, boss, hp, true, &[], None)?, hp);
    drain_events(&mut w)?;
    assert!(!w.entities.contains_key(&boss));
    let wounded = w
        .entities
        .of_kind(WOUNDED)
        .next()
        .context("4% death hook did not spawn Wounded Thessal")?
        .id;
    assert!(w.entities[&wounded].pos.distance(corpse) <= 0.101);

    advance(&mut w, 1400)?;
    assert!(said(&mut inbox, wounded, QUESTION)?);
    d.worlds.insert(1, w);
    Ok((d, player, wounded, inbox))
}

#[test]
fn dying_thessal_correct_public_answer_tosses_loot_bearing_coral_gifts() -> Result<()> {
    let (mut d, player, wounded, mut inbox) = dying_thessal()?;
    d.chat(
        player,
        "He lives and reigns and conquers the world".into(),
        Instant::now(),
    )?;
    let w = d.resolve(Target::Player(player))?;
    let hp = w.entities[&wounded].hp;
    assert_eq!(w.damage_enemy(player, wounded, hp, true, &[], None)?, 0);
    advance(w, 1000)?;
    assert!(said(&mut inbox, wounded, THANKS)?);
    let mut landings = Vec::new();
    while let Ok(p) = inbox.try_recv() {
        if p.id == wire::SHOW_EFFECT {
            let mut r = wire::Reader::new(&p.body);
            if r.u8()? == 4 && r.i32()? == wounded {
                landings.push(Pos {
                    x: r.f32()?,
                    y: r.f32()?,
                });
            }
        }
    }
    assert_eq!(landings.len(), 3);
    assert_eq!(
        w.entities.of_kind(CORAL_GIFT).count(),
        0,
        "gifts landed before the toss delay"
    );

    advance(w, 1500)?;
    let gifts: Vec<_> = w.entities.of_kind(CORAL_GIFT).collect();
    assert_eq!(gifts.len(), 3);
    let origin = w.entities[&wounded].pos;
    for (landing, angle) in landings.into_iter().zip([90_f32, 210., 330.]) {
        let range = origin.distance(landing);
        assert!((5.0..=7.0).contains(&range));
        let angle = angle.to_radians();
        let expected = Pos {
            x: origin.x + range * angle.cos(),
            y: origin.y + range * angle.sin(),
        };
        assert!(landing.distance(expected) < 0.001);
        assert!(
            gifts
                .iter()
                .any(|e| *e.parent == Some(wounded) && e.pos.distance(landing) == 0.)
        );
    }

    let gift = gifts[0].id;
    assert_eq!(w.entities[&gift].hp, 1200);
    // Capture an ordinary loot seed that allocates only the recovered Coral Juice row.
    w.rng = rand::rngs::StdRng::seed_from_u64(0);
    assert_eq!(w.damage_enemy(player, gift, 1200, true, &[], None)?, 1200);
    drain_events(w)?;
    assert!(!w.entities.contains_key(&gift));
    let bags: Vec<_> = w
        .bag_expiry
        .keys()
        .map(|id| &w.entities[id])
        .filter(|e| e.drop_source.as_deref() == Some("Coral Gift"))
        .collect();
    assert_eq!(bags.len(), 1);
    assert_eq!(bags[0].items[0], CORAL_JUICE);
    let account = w.players[&player].character.account;
    assert!(bags[0].accessible(account));
    assert!(!bags[0].accessible(account + 1));

    advance(w, 2300)?;
    drain_events(w)?;
    assert!(!w.entities.contains_key(&wounded));
    assert_eq!(w.entities.of_kind(CORAL_GIFT).count(), 2);
    Ok(())
}

#[test]
fn dying_thessal_wrong_answer_times_out_into_rage_then_decays() -> Result<()> {
    let (mut d, player, wounded, mut inbox) = dying_thessal()?;
    d.chat(player, "No, he does not.".into(), Instant::now())?;
    let w = d.resolve(Target::Player(player))?;
    advance(w, 14_000)?;
    assert!(!said(&mut inbox, wounded, RAGE)?);
    assert!(w.entities.contains_key(&wounded));
    assert!(!w.bullets.iter().any(|b| b.owner == wounded));

    advance(w, 1400)?;
    assert!(said(&mut inbox, wounded, RAGE)?);
    assert!(w.bullets.iter().any(|b| b.owner == wounded));
    advance(w, 6200)?;
    drain_events(w)?;
    assert!(!w.entities.contains_key(&wounded));
    assert_eq!(w.entities.of_kind(CORAL_GIFT).count(), 0);
    Ok(())
}
