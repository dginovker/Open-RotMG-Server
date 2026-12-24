use super::*;

pub(super) fn compile(e: &Element, link: &Link<'_>) -> Result<Vec<HolidayWindow>> {
    e.qualified_attributes(&["id"])?;
    let holiday = e.required("id")?;
    ensure!(
        e.required("provenance")? == "authored",
        "holiday schedules are authored"
    );
    let origin = RowOrigin {
        provenance: Provenance::Authored,
        origin: e.required("origin")?.to_owned(),
        reason: e.required("reason")?.to_owned(),
    };
    let mut groups = BTreeMap::new();
    for g in e.children.iter().filter(|c| c.tag == "Sources") {
        g.attributes(&["id"])?;
        g.leaf()?;
        ensure!(
            groups.insert(g.required("id")?, names(&g.text)?).is_none(),
            "duplicate holiday source group"
        );
    }
    e.children
        .iter()
        .filter(|c| c.tag != "Sources")
        .map(|w| {
            (|| {
                ensure!(w.tag == "Window", "unknown Holiday child {}", w.tag);
                w.attributes(&["id", "start", "end"])?;
                let mut window = HolidayWindow {
                    id: w.required("id")?.to_owned(),
                    start: date(w.required("start")?)?,
                    end: date(w.required("end")?)?,
                    loot: BTreeMap::new(),
                    grounds: BTreeMap::new(),
                    scenery: BTreeMap::new(),
                };
                ensure!(window.start < window.end, "window must end after it starts");
                ensure!(!w.children.is_empty(), "empty holiday window");
                for c in &w.children {
                    (|| {
                        c.leaf()?;
                        if c.tag == "Ground" {
                            c.attributes(&["world", "from", "to"])?;
                            let (from, to) = (ground(c, "from", link)?, ground(c, "to", link)?);
                            ensure!(from != to, "ground swap must change the ground");
                            window
                                .grounds
                                .entry(c.required("world")?.to_owned())
                                .or_default()
                                .push((from, to));
                            return Ok(());
                        }
                        let scenery = match c.tag.as_str() {
                            "Swap" => {
                                c.attributes(&["world", "from", "to"])?;
                                let (from, to) = (
                                    link.object(c.required("from")?)?,
                                    link.object(c.required("to")?)?,
                                );
                                ensure!(from != to, "scenery swap must change the object");
                                Some(Scenery::Swap { from, to })
                            }
                            "Place" => {
                                c.attributes(&["world", "object", "at"])?;
                                Some(Scenery::Place {
                                    object: link.object(c.required("object")?)?,
                                    at: c
                                        .required("at")?
                                        .split_whitespace()
                                        .map(cell)
                                        .collect::<Result<_>>()?,
                                })
                            }
                            _ => None,
                        };
                        if let Some(rule) = scenery {
                            window
                                .scenery
                                .entry(c.required("world")?.to_owned())
                                .or_default()
                                .push(rule);
                            return Ok(());
                        }
                        ensure!(
                            c.tag == "SoulboundLoot" || c.tag == "Loot",
                            "unknown holiday rule {}",
                            c.tag
                        );
                        c.attributes(&["sources", "prob", "threshold"])?;
                        let mut pool = names(&c.text)?
                            .into_iter()
                            .map(|name| link.object(name))
                            .collect::<Result<Vec<_>>>()?;
                        pool.sort_unstable();
                        ensure!(
                            pool.windows(2).all(|pair| pair[0] < pair[1]),
                            "duplicate holiday item"
                        );
                        let sources = c.required("sources")?;
                        let sources = match groups.get(sources) {
                            Some(group) => group.clone(),
                            None => names(sources)?,
                        };
                        for name in sources {
                            let row = LootRow {
                                row_origin: Some(origin.clone()),
                                ownership: if c.tag == "Loot" {
                                    LootOwnership::Public
                                } else {
                                    LootOwnership::Private
                                },
                                category: None,
                                tier: None,
                                pool: pool.clone(),
                                probability: probability(c.required("prob")?)?,
                                threshold: c.optional("threshold", probability)?.unwrap_or(0.),
                                min: 0,
                                max: None,
                                source: Source {
                                    object: name.to_owned(),
                                    path: format!("Holiday {holiday}/{}", window.id),
                                    ..c.source.clone()
                                },
                            };
                            window.loot.entry(link.object(name)?).or_default().push(row);
                        }
                        Ok(())
                    })()
                    .with_context(|| c.context())?;
                }
                Ok(window)
            })()
            .with_context(|| w.context())
        })
        .collect()
}

fn ground(e: &Element, key: &str, link: &Link<'_>) -> Result<u8> {
    let [id] = link.grounds(e.required(key)?)?[..] else {
        bail!("{key} requires one ground");
    };
    Ok(id)
}

fn cell(s: &str) -> Result<(i32, i32)> {
    let (x, y) = s
        .split_once(',')
        .with_context(|| format!("invalid map cell {s:?}; expected x,y"))?;
    Ok((x.parse()?, y.parse()?))
}

/// Strict `YYYY-MM-DD` to YYYYMMDD, so a typo fails content load instead of silently never opening.
fn date(s: &str) -> Result<u32> {
    let shape = s.len() == 10
        && s.char_indices().all(|(i, c)| {
            if i == 4 || i == 7 {
                c == '-'
            } else {
                c.is_ascii_digit()
            }
        });
    ensure!(shape, "invalid UTC date {s:?}; expected YYYY-MM-DD");
    let (year, month, day): (u32, u32, u32) = (s[..4].parse()?, s[5..7].parse()?, s[8..].parse()?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        28 + u32::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    ensure!(
        (1..=12).contains(&month) && (1..=days[month as usize - 1]).contains(&day),
        "invalid UTC date {s:?}"
    );
    Ok(year * 10_000 + month * 100 + day)
}
