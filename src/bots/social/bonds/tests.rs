use super::*;

/// Rue, a person, beside the player and another bot out of reach.
fn run(template: &str) -> (Content, PlayerView, Brain) {
    let (c, mut v) = quest_tests::fixture();
    v.map.name = if template == "realm" { "Realm" } else { "Run" }.into();
    v.map.template = Some(template.into());
    v.objects.clear();
    for (id, name, x) in [(50, "Rue", 12.5), (60, "Far", 40.5)] {
        let mut p = quest_tests::fixture().1.objects.remove(0);
        (p.id, p.account, p.name) = (id, Some(id), name.into());
        (p.kind, p.hp, p.position) = (v.character.class, 100, Pos { x, y: 10.5 });
        v.objects.push(p);
    }
    let mut brain = Brain::new(ARCHETYPES[0], &v);
    brain.holiday.humans = [50].into();
    (c, v, brain)
}
fn remembered(brain: &Brain) -> Vec<(i32, Interaction)> {
    let episodes = brain.mind.social.episodes.iter();
    episodes
        .map(|e| (e.account, e.interaction.clone()))
        .collect()
}
fn follow(waiting: Option<Pos>) -> Option<dialogue::Agreement> {
    Some(dialogue::Agreement {
        partner: "Rue".into(),
        player: 50,
        waiting,
    })
}

#[test]
fn a_minute_in_a_dungeon_or_on_an_agreed_outing_is_remembered_once() {
    let here = Pos { x: 10.5, y: 10.5 };
    for (template, agreement, counts) in [
        ("abyss-of-demons", None, true),
        ("realm", None, false),
        ("realm", follow(None), true),
        ("realm", follow(Some(here)), false),
        ("nexus", follow(None), false),
    ] {
        let (c, mut v, mut brain) = run(template);
        if template == "nexus" {
            v.map.name = "Nexus".into();
        }
        let what = format!("{template} {}", agreement.is_some());
        brain.agreement = agreement;
        for second in 0..180 {
            assert_eq!(brain.bond(&v, &c), counts && second == 60, "{what}");
            v.elapsed_ms += 1000;
        }
        let expected = [(50, Interaction::Adventured)];
        assert_eq!(remembered(&brain), expected[..usize::from(counts)]);
    }
}

#[test]
fn a_boss_beaten_together_is_not_one_that_was_left_behind() {
    for (moved, survived) in [(false, true), (true, false)] {
        let (c, mut v, mut brain) = run("abyss-of-demons");
        let mut boss = quest_tests::fixture().1.objects.remove(0);
        (boss.kind, boss.hp, boss.max_hp) = (0x90a, 10, 100);
        boss.position = v.position;
        v.objects.push(boss);
        assert!(!brain.bond(&v, &c));
        v.objects.pop();
        v.elapsed_ms += 200;
        v.position.x += if moved { 8. } else { 0. };
        assert_eq!(brain.bond(&v, &c), survived);
        let expected = [(50, Interaction::BeatBoss)];
        assert_eq!(remembered(&brain), expected[..usize::from(survived)]);
    }
}

#[test]
fn only_a_neighbors_death_is_remembered() {
    let (c, mut v, mut brain) = run("realm");
    brain.bond(&v, &c);
    v.objects.clear();
    for (victim, seen) in [("Far", 0), ("Stranger", 0), ("Rue", 1)] {
        let mut out = wire::Writer::new();
        out.utf("").i32(-1).i32(0).u8(0).utf("");
        out.utf(&format!("{victim} died at level 9, killed by Medusa"))
            .utf("");
        let packet = Packet {
            id: wire::TEXT,
            body: out.0,
        };
        brain.receive(packet, &v, &c).unwrap();
        assert_eq!(brain.bond(&v, &c), seen == 1, "{victim}");
        assert_eq!(remembered(&brain).len(), seen);
    }
    assert_eq!(remembered(&brain), [(50, Interaction::SawDie)]);
}
