//! Render the household forecast locally. No public image URL or stored copy.
use super::*;
use forecast::{Comparison, Payday};
use resvg::{tiny_skia, usvg};
use std::fmt::Write;

const INK: &str = "#1b322e";
const MUTED: &str = "#50665f";
const PINE: &str = "#12664f";
const LATE: &str = "#c55322";

fn name(value: &str, limit: usize) -> String {
    let mut width = 0;
    let mut label = String::new();
    for c in value.chars() {
        width += match c {
            'i' | 'j' | 'l' | ' ' | '.' => 1,
            'M' | 'W' | 'm' | 'w' | '@' => 4,
            _ if c.is_ascii_lowercase() => 2,
            _ => 3,
        };
        if width > limit {
            label.push('…');
            break;
        }
        label.push(c);
    }
    label.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn month(d: Date) -> i32 {
    i32::from(d.year()) * 12 + i32::from(d.month())
}

fn finish(trial: &Comparison, id: i64) -> Option<&str> {
    trial.after.goal(id)?.funded.as_deref()
}

fn label(trial: &Comparison, rule: &Rule, year: i16, lang: Language) -> (String, bool) {
    if rule.target.is_none() {
        return (lang.pick("Ongoing", "Doorlopend", "Deurlopend").into(), false);
    }
    let old = trial.before.goal(rule.id).and_then(|g| g.funded.as_deref());
    let new = finish(trial, rule.id);
    let Some(end) = new.and_then(|s| day(s).ok()) else {
        return (
            lang.pick("Beyond forecast", "Buiten prognose", "Buite raming").into(),
            old.is_some(),
        );
    };
    if old != new
        && let Some(start) = old.and_then(|s| day(s).ok())
    {
        let fmt = if end.year() == year && start.year() == year {
            "%-d %b"
        } else {
            "%b ’%y"
        };
        return (
            format!("{} → {}", lang.date(start, fmt), lang.date(end, fmt)),
            end > start,
        );
    }
    (
        format!(
            "{} {}",
            lang.pick("Ready", "Klaar", "Gereed"),
            lang.date(end, if end.year() == year { "%-d %b" } else { "%-d %b %Y" })
        ),
        false,
    )
}

fn headline(trial: &Comparison, edit: &Edit, lang: Language) -> String {
    if !trial.allowed {
        if let Edit::Holiday { rule, .. } = edit
            && let Some(trip) = trial.after.goal(rule.id)
        {
            for (gap, due) in [(trip.deposit_gap, &rule.deposit_by), (trip.due_gap, &rule.deadline)] {
                if gap > 0
                    && let Some(d) = due.as_deref().and_then(|d| day(d).ok())
                {
                    return format!(
                        "{} {} {}",
                        lang.amount(gap),
                        lang.pick("short by", "tekort op", "kort teen"),
                        lang.date(d, "%-d %b %Y")
                    );
                }
            }
        }
        return lang
            .pick(
                "Doesn’t fit the current budget",
                "Past niet binnen het budget",
                "Pas nie in die begroting nie",
            )
            .into();
    }
    let changes: Vec<_> = trial
        .after
        .goals
        .iter()
        .filter_map(|goal| {
            let old = day(trial.before.goal(goal.id)?.funded.as_deref()?).ok()?;
            let new = goal.funded.as_deref().and_then(|s| day(s).ok());
            (new != Some(old)).then_some((goal.id, new.map(|d| month(d) - month(old))))
        })
        .collect();
    let later = changes.iter().filter(|(_, delta)| delta.is_none_or(|n| n >= 0)).count();
    if later > 1 {
        return say!(
            lang,
            "{later} goals finish later",
            "{later} doelen schuiven op",
            "{later} doelwitte skuif later"
        );
    }
    if later == 0 && trial.after.warning.is_some() {
        return lang
            .pick(
                "Check the payment deadlines",
                "Controleer de betaaldatums",
                "Gaan die betaaldatums na",
            )
            .into();
    }
    if later == 0 && changes.len() > 1 {
        return format!(
            "{} {}",
            changes.len(),
            lang.pick(
                "goals finish earlier",
                "doelen zijn eerder klaar",
                "doelwitte is vroeër gereed"
            )
        );
    }
    if let Some(&(id, delta)) = changes.iter().find(|(_, d)| later == 0 || d.is_none_or(|n| n >= 0))
        && let Some(card) = trial.cards.iter().find(|c| c.rule.id == id)
    {
        let goal = name(&card.rule.name, 36);
        let Some(n) = delta else {
            return say!(
                lang,
                "{goal} · beyond forecast",
                "{goal} · buiten prognose",
                "{goal} · buite raming"
            );
        };
        if n == 0 {
            return say!(
                lang,
                "{goal} · same month",
                "{goal} · zelfde maand",
                "{goal} · selfde maand"
            );
        }
        let direction = if n < 0 {
            lang.pick("earlier", "eerder", "vroeër")
        } else {
            "later"
        };
        let unit = if n.abs() == 1 {
            lang.pick("month", "maand", "maand")
        } else {
            lang.pick("months", "maanden", "maande")
        };
        return format!("{goal} · {} {unit} {direction}", n.abs());
    }
    lang.pick(
        "No existing goal finishes later",
        "Geen bestaand doel schuift op",
        "Geen bestaande doel skuif later nie",
    )
    .into()
}

fn contribution(pay: &Payday, id: i64) -> i64 {
    pay.amounts.get(&id).copied().unwrap_or(0)
}

fn budget_row(svg: &mut String, y: usize, title: &str, old: i64, new: i64, lang: Language) -> Option<()> {
    let delta = match new.cmp(&old) {
        std::cmp::Ordering::Equal => "—".into(),
        std::cmp::Ordering::Greater => format!("+{}", lang.amount(new - old)),
        _ => lang.amount(new - old),
    };
    let color = match new.cmp(&old) {
        std::cmp::Ordering::Less => "#a13f1b",
        std::cmp::Ordering::Greater => PINE,
        _ => MUTED,
    };
    let (a, b) = (lang.amount(old), lang.amount(new));
    let size = 15.min(116 / a.chars().count().max(b.chars().count()).max(delta.chars().count()));
    if size < 12 {
        return None;
    }
    write!(
        svg,
        r#"<g transform="translate(0 {y})"><text x="16" font-size="14">{title}</text>
        <g text-anchor="end" font-size="{size}">
        <text x="222" fill="{MUTED}">{a}</text><text x="298" font-weight="700">{b}</text>
        <text x="382" fill="{color}" font-weight="700">{delta}</text></g></g>"#
    )
    .ok()
}

fn draw(trial: &Comparison, edit: &Edit, demo: bool, earlier: Option<i64>, lang: Language) -> Option<String> {
    let (before, after) = (&trial.before, &trial.after);
    if before.missing.is_some() || after.missing.is_some() {
        return None;
    }
    let (current, proposed) = (before.schedule.first()?, after.schedule.first()?);
    let first = day(&proposed.date).ok()?;
    let last = day(&after.schedule.get(11)?.date).ok()?;
    let (focus, title, price) = match edit {
        Edit::Holiday { rule, .. } => {
            let price = lang.amount(rule.target?);
            let room = 35_usize.saturating_sub(price.chars().count().saturating_sub(5) * 2);
            (Some(rule.id), name(&rule.name, room), price)
        }
        Edit::Order { .. } => (
            None,
            lang.pick("New priorities", "Nieuwe volgorde", "Nuwe volgorde").into(),
            String::new(),
        ),
        Edit::Replan => (
            None,
            lang.pick("Revised plan", "Aangepast plan", "Hersiene plan").into(),
            String::new(),
        ),
        _ => return None,
    };
    let (a, b) = if let Some(old) = earlier {
        let prior = lang.amount(old);
        if prior == price || prior.chars().count().max(price.chars().count()) > 7 {
            (
                lang.pick("Option A", "Optie A", "Opsie A").into(),
                lang.pick("Option B", "Optie B", "Opsie B").into(),
            )
        } else {
            (prior, price.clone())
        }
    } else {
        (
            lang.pick("Current", "Huidig", "Huidig").into(),
            lang.pick("Proposed", "Voorstel", "Voorstel").into(),
        )
    };
    let mut goals: Vec<_> = trial
        .cards
        .iter()
        .map(|c| &c.rule)
        .filter(|r| {
            after.goal(r.id).is_some()
                && (Some(r.id) == focus
                    || before
                        .schedule
                        .iter()
                        .chain(&after.schedule)
                        .any(|p| contribution(p, r.id) > 0))
        })
        .collect();
    goals.sort_by_key(|r| {
        (
            Some(r.id) != focus,
            before.goal(r.id).and_then(|g| g.funded.as_deref()) == finish(trial, r.id),
            r.target.is_none(),
            contribution(current, r.id) == contribution(proposed, r.id),
        )
    });
    if goals.is_empty() {
        return None;
    }
    let extra = goals.len().saturating_sub(4);
    goals.truncate(4);
    let budget = 151 + goals.len() * 44;
    let bottom = budget + 74 + (goals.len() + usize::from(extra > 0)) * 25;
    let height = bottom + 53;
    let verdict = if !trial.allowed {
        lang.pick("BUDGET SHORTFALL", "TEKORT", "TEKORT")
    } else if trial.after.warning.is_some() {
        lang.pick("CHECK DEADLINES", "CHECK DATUMS", "GAAN DATUMS NA")
    } else if earlier.is_some() {
        lang.pick("OPTION A → B", "OPTIE A → B", "OPSIE A → B")
    } else {
        lang.pick("FITS THE BUDGET", "PAST BINNEN BUDGET", "PAS IN BEGROTING")
    };
    let badge = if demo {
        format!("DEMO   /   {verdict}")
    } else {
        say!(
            lang,
            "PREVIEW   /   {verdict}",
            "VOORBEELD   /   {verdict}",
            "VOORBEELD   /   {verdict}"
        )
    };
    let status = headline(trial, edit, lang);
    let axis = if first.year() == last.year() {
        format!(
            "{} · {}",
            lang.pick("Paydays", "Betaaldagen", "Betaaldae"),
            first.year()
        )
    } else {
        format!("{}–{}", lang.date(first, "%b ’%y"), lang.date(last, "%b ’%y"))
    };
    let header = if trial.allowed { "#115441" } else { "#863719" };
    let accent = if trial.allowed { "#bdebd7" } else { "#ffddc6" };
    let extra_time = lang.pick("Extra time", "Extra tijd", "Ekstra tyd");
    let payday = lang.pick("payday", "betaaldag", "betaaldag");
    let available = lang.pick("after bills &amp; spending", "na alle uitgaven", "ná alle uitgawes");
    let change = lang.pick("Change", "Verschil", "Verskil");
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="{}" viewBox="0 0 400 {height}" font-family="Inter" fill="{INK}">
        <rect width="400" height="{height}" fill="#f9faf6"/>
        <rect width="400" height="92" fill="{header}"/>
        <g fill="#fff" font-weight="700">
        <text x="16" y="21" font-size="12" fill="{accent}" letter-spacing="1.2">{badge}</text>
        <text x="383" y="21" font-size="15" text-anchor="end" fill="{accent}">huisie</text>
        <text x="15" y="53" font-size="26">{title}</text>
        <text x="383" y="53" font-size="25" text-anchor="end">{price}</text>
        <text x="16" y="78" font-size="16">{status}</text></g>
        <g font-size="13" font-weight="700">
        <rect x="16" y="107" width="15" height="7" rx="3" fill="#9caea9"/><text x="37" y="115">{a}</text>
        <rect x="106" y="107" width="15" height="7" rx="3" fill="{PINE}"/><text x="127" y="115">{b}</text>
        <rect x="207" y="107" width="15" height="7" rx="3" fill="{LATE}"/><text x="228" y="115">{extra_time}</text>
        <text x="16" y="142" fill="{MUTED}">{axis}</text></g>"##,
        height * 3
    );
    for (i, pay) in after.schedule.iter().take(12).enumerate() {
        let x = 145 + i * 20;
        let d = day(&pay.date).ok()?;
        let m = lang.date(d, "%b").chars().next()?.to_ascii_uppercase();
        let shade = if i % 2 == 0 { "#e9efea" } else { "#f1f4ef" };
        write!(svg, r#"<g transform="translate({x} 0)"><text text-anchor="middle" x="9" y="142" font-size="13" font-weight="700" fill="{MUTED}">{m}</text>
            <rect y="150" width="19" height="{}" rx="3" fill="{shade}"/></g>"#,budget-156).ok()?;
    }
    for (row, r) in goals.iter().enumerate() {
        let y = 163 + row * 44;
        let (date, later) = label(trial, r, first.year(), lang);
        let color = if later { "#aa4015" } else { MUTED };
        let goal = name(&r.name, 33);
        write!(
            svg,
            r#"<g transform="translate(0 {y})">
            <text x="16" y="1" font-size="13.5" font-weight="700">{goal}</text>
            <text x="16" y="18" font-size="13" fill="{color}">{date}</text>"#
        )
        .ok()?;
        let old = before.goal(r.id).and_then(|g| g.funded.as_ref());
        for (i, (a, b)) in before.schedule.iter().zip(&after.schedule).take(12).enumerate() {
            let x = 145 + i * 20;
            if contribution(a, r.id) > 0 {
                write!(
                    svg,
                    r##"<rect x="{x}" y="-5" width="18" height="6" rx="2" fill="#9caea9"/>"##
                )
                .ok()?;
            }
            if contribution(b, r.id) > 0 {
                let fill = if old.is_some_and(|d| &b.date > d) { LATE } else { PINE };
                write!(
                    svg,
                    r#"<rect x="{x}" y="4" width="18" height="11" rx="2" fill="{fill}"/>"#
                )
                .ok()?;
            }
        }
        svg.push_str("</g>");
    }
    let total = lang.amount(proposed.capacity);
    write!(
        svg,
        r##"<g transform="translate(0 {budget})">
        <rect width="400" height="1" fill="#cfddd6"/>
        <text x="16" y="27" font-size="17" font-weight="700">{} {payday}</text>
        <text x="382" y="27" text-anchor="end" font-size="14" font-weight="700">{total} {available}</text>
        <g fill="{MUTED}" font-size="12" font-weight="700" text-anchor="end">
        <text x="222" y="50">{a}</text><text x="298" y="50">{b}</text><text x="382" y="50">{change}</text></g></g>"##,
        lang.date(first, "%-d %b")
    )
    .ok()?;
    let mut y = budget + 74;
    for r in &goals {
        budget_row(
            &mut svg,
            y,
            &name(&r.name, 35),
            contribution(current, r.id),
            contribution(proposed, r.id),
            lang,
        )?;
        y += 25;
    }
    if extra > 0 {
        let rest = |p: &Payday| p.capacity - p.free - goals.iter().map(|r| contribution(p, r.id)).sum::<i64>();
        budget_row(
            &mut svg,
            y,
            &format!(
                "{extra} {}",
                if extra == 1 {
                    lang.pick("other goal", "ander doel", "ander doel")
                } else {
                    lang.pick("other goals", "andere doelen", "ander doelwitte")
                }
            ),
            rest(current),
            rest(proposed),
            lang,
        )?;
    }
    let shade = if proposed.free < proposed.cushion {
        "#ffeadc"
    } else {
        "#e1efe6"
    };
    write!(
        svg,
        r#"<rect x="0" y="{}" width="400" height="66" fill="{shade}"/>"#,
        bottom - 14
    )
    .ok()?;
    budget_row(
        &mut svg,
        bottom + 9,
        lang.pick("Left over", "Over", "Oor"),
        current.free,
        proposed.free,
        lang,
    )?;
    let cushion = lang.amount(proposed.cushion);
    let note = if proposed.free < proposed.cushion {
        format!(
            "{} {}",
            lang.amount(proposed.cushion - proposed.free),
            say!(
                lang,
                "short of the {cushion} cushion",
                "tekort voor de buffer van {cushion}",
                "kort vir die buffer van {cushion}"
            )
        )
    } else if current.cushion != proposed.cushion {
        format!(
            "{} · {} → {cushion}",
            lang.pick("Cushion", "Buffer", "Buffer"),
            lang.amount(current.cushion)
        )
    } else if proposed.cushion == 0 {
        lang.pick("No cushion set", "Geen buffer ingesteld", "Geen buffer gestel nie")
            .into()
    } else if proposed.free == proposed.cushion {
        say!(
            lang,
            "The {cushion} cushion stays intact",
            "De buffer van {cushion} blijft intact",
            "Die buffer van {cushion} bly behoue"
        )
    } else {
        say!(
            lang,
            "Includes the {cushion} cushion",
            "Inclusief de buffer van {cushion}",
            "Sluit die buffer van {cushion} in"
        )
    };
    write!(
        svg,
        r#"<text x="16" y="{}" font-size="13" fill="{MUTED}">{note}</text></svg>"#,
        bottom + 33
    )
    .ok()?;
    Some(svg)
}

pub(super) fn chart(
    trial: &Comparison,
    edit: &Edit,
    demo: bool,
    earlier: Option<i64>,
    lang: Language,
) -> Option<Vec<u8>> {
    let svg = draw(trial, edit, demo, earlier, lang)?;
    static FONTS: std::sync::LazyLock<usvg::FontdbResolver> = std::sync::LazyLock::new(|| {
        usvg::FontdbResolver::new(|| {
            let mut db = usvg::fontdb::Database::new();
            db.load_font_data(include_bytes!("fonts/Inter-Regular.ttf").to_vec());
            db.load_font_data(include_bytes!("fonts/Inter-Bold.ttf").to_vec());
            db
        })
    });
    let resolver = usvg::Resolvers {
        font: &*FONTS,
        ..Default::default()
    };
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default(), &resolver).ok()?;
    let size = tree.size().to_int_size();
    let mut pixels = tiny_skia::Pixmap::new(size.width(), size.height())?;
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixels.as_mut());
    pixels.encode_png().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_real_paydays_across_years_and_marks_missing_or_unsafe_plans() {
        let state = demo::figures(day("2027-07-26").unwrap()).unwrap();
        let holiday = |amount, cushion| Edit::Holiday {
            rule: Rule {
                target: Some(amount),
                status: Stage::Active,
                fixed: true,
                name: "R&D <Porto>".into(),
                ..state.cards[4].rule.clone()
            },
            cushion,
        };
        let edit = holiday(150_000, None);
        let mut trial = forecast::compare(&state, &edit).unwrap();
        let svg = draw(&trial, &edit, false, None, Language::English).unwrap();
        for label in [
            "Aug ’27–Jul ’28",
            "R&amp;D &lt;Porto&gt;",
            "Replacement car · 1 month later",
            "Jan ’28 → Feb ’28",
            "−€175",
            "−€200",
            "+€375",
            "€100 cushion stays intact",
        ] {
            assert!(svg.contains(label), "{label}");
        }
        assert!(!svg.contains("Washing machine"));
        for (lang, direction) in [
            (Language::Dutch, "1 maand later"),
            (Language::Afrikaans, "1 maand later"),
        ] {
            let translated = draw(&trial, &edit, false, None, lang).unwrap();
            assert!(translated.contains(direction) && !translated.contains("cushion"));
            assert!(chart(&trial, &edit, false, None, lang).is_some());
        }
        trial.after.missing = Some("Check the balance".into());
        assert!(draw(&trial, &edit, false, None, Language::English).is_none());
        let reduced = holiday(150_000, Some(5000));
        let trial = forecast::compare(&state, &reduced).unwrap();
        let svg = draw(&trial, &reduced, false, None, Language::English).unwrap();
        assert!(svg.contains("Cushion · €100 → €50"));
        assert!(!svg.contains("stays intact"));
        let blocked = holiday(1_500_000, None);
        let trial = forecast::compare(&state, &blocked).unwrap();
        let svg = draw(&trial, &blocked, false, None, Language::English).unwrap();
        assert!(svg.contains("€13,400 short by 30 Nov 2027"));
    }
}
