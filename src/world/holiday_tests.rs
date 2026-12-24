use super::*;

#[test]
fn holiday_nexus_is_snowy_and_decorated_only_while_the_clock_date_is_inside_its_window() {
    let content = test_content();
    let game = content.game.as_ref().unwrap();
    let map = Arc::new(Map::load(std::path::Path::new("data/nexus.wmap"), &content).unwrap());
    let ground = |name: &str| {
        *content
            .ground_names
            .iter()
            .find(|(_, n)| *n == name)
            .unwrap()
            .0
    };
    let (grass, snow) = (ground("Grass"), ground("Snow"));
    let count = |m: &Map, g| m.cells.iter().filter(|c| c.ground == g).count();
    assert!(count(&map, grass) > 0);
    let clock = crate::clock::Clock::default();
    for closed in [20261218, 20270106] {
        clock.set_utc_date(closed);
        let kept = holiday_map(game, "nexus", clock.utc_date(), map.clone()).unwrap();
        assert!(Arc::ptr_eq(&kept, &map), "{closed}");
    }
    for open in [20261219, 20261231, 20270101, 20270105] {
        clock.set_utc_date(open);
        let snowy = holiday_map(game, "nexus", clock.utc_date(), map.clone()).unwrap();
        assert_eq!(count(&snowy, grass), 0, "{open}");
        assert!(count(&snowy, ground("Snow White")) > 100, "paved plaza");
        assert_eq!(count(&snowy, snow), count(&map, snow) + count(&map, grass));
        let near_spawn = |name: &str| {
            let kind = content
                .objects
                .values()
                .find(|o| o.name == name)
                .unwrap()
                .kind;
            snowy.cells.iter().enumerate().any(|(i, c)| {
                c.object == Some(kind)
                    && map.spawns.iter().any(|&(x, y)| {
                        let (w, i) = (map.width as usize, i as f32);
                        let row = (i / w as f32).floor();
                        (i - row * w as f32 - x).abs() < 7. && (row - y).abs() < 7.
                    })
            })
        };
        for sight in ["Fir Tree 2", "Snowman", "Elf"] {
            assert!(
                near_spawn(sight),
                "{sight} is on screen where players arrive"
            );
        }
        for (after, before) in snowy.cells.iter().zip(&map.cells) {
            assert_eq!(after.region, before.region);
            assert!(before.region == 0 || after.object == before.object);
        }
        World::new(content.clone().into(), snowy).expect("decorated Nexus builds");
    }
    clock.set_utc_date(20261225);
    let vault = holiday_map(game, "vault", clock.utc_date(), map.clone()).unwrap();
    assert!(Arc::ptr_eq(&vault, &map));
}
