//! Suggestions use spending caps, never an estimated venue price or a board write.
use super::*;
use intake::{
    conversation::{Theme, choice_index},
    prices::Line,
};

#[derive(Serialize, Deserialize)]
pub(super) struct Ideas {
    theme: Theme,
    limit: Option<(i64, bool)>,
    window: Option<slots::Search>,
    free: bool,
}

fn options(theme: Theme, lang: Language, free: bool) -> [(&'static str, i64); 2] {
    if free {
        let home = lang.pick(
            "Recreate your first date at home",
            "Beleef je eerste afspraak thuis opnieuw",
            "Herleef jul eerste afspraak by die huis",
        );
        let walk = lang.pick("Take a photo walk", "Maak een fotowandeling", "Stap en neem foto’s");
        let album = lang.pick(
            "Make a shared album of favourite pictures",
            "Maak samen een fotoalbum",
            "Maak saam ’n fotoalbum",
        );
        let park = lang.pick(
            "Watch the sunset at a nearby park",
            "Bekijk de zonsondergang in het park",
            "Kyk na die sonsondergang in die park",
        );
        return match theme {
            Theme::AtHome | Theme::Indoors => [(home, 0), (album, 0)],
            Theme::Outdoors => [(walk, 0), (park, 0)],
            _ => [(home, 0), (walk, 0)],
        };
    }
    use Theme::*;
    let picnic = lang.pick(
        "A picnic with your favourite snacks",
        "Een picknick met jullie favoriete hapjes",
        "’n Piekniek met julle gunstelinghappies",
    );
    let photos = lang.pick(
        "A photo walk and coffee",
        "Een fotowandeling met koffie",
        "’n Fotostappie en koffie",
    );
    let baking = lang.pick(
        "Bake each other’s favourite dessert",
        "Bak elkaars lievelingstoetje",
        "Bak mekaar se gunstelingnagereg",
    );
    let games = lang.pick(
        "A café card game over hot chocolate",
        "Kaarten met warme chocolademelk in een café",
        "Speel kaarte met warm sjokolade in ’n kafee",
    );
    let memories = lang.pick(
        "Make a scrapbook of your first dates",
        "Maak een fotoboek van jullie eerste dates",
        "Maak ’n album van julle eerste afsprake",
    );
    match theme {
        Outdoors => [(picnic, 2500), (photos, 1500)],
        Indoors => [(games, 1800), (baking, 1200)],
        AtHome => [(baking, 1200), (memories, 800)],
        Creative => [(memories, 800), (photos, 1500)],
        Together => [(photos, 1500), (baking, 1200)],
    }
}

fn theme(line: &Line) -> Option<Theme> {
    if line.has(&["at home", "thuis", "by die huis"]) {
        Some(Theme::AtHome)
    } else if line.has(&["outdoor", "outside", "buiten", "buite"]) {
        Some(Theme::Outdoors)
    } else if line.has(&["indoor", "inside", "binnen", "binnenshuis"]) {
        Some(Theme::Indoors)
    } else if line.has(&["creative", "creatief", "kreatief"]) {
        Some(Theme::Creative)
    } else {
        None
    }
}

pub(super) async fn preview(scope: &Scope, lines: &[Line], d: &Discussion, request: &Help) -> Result<Option<Answer>> {
    let Some(line) = lines.last() else { return Ok(None) };
    let lang = d.language;
    if !line.clear
        || matches!(
            request,
            Help::Follow {
                action: Follow::StartOver | Follow::Dismiss | Follow::Bought
            }
        )
    {
        return Ok(None);
    }
    if let Some(old) = &d.explore
        && let Some(n) = choice_index(&line.text)
    {
        return idea(options(old.theme, lang, old.free)[n].0.into(), lang)
            .await
            .map(Some);
    }
    let ask = line.has(&[
        "brainstorm",
        "suggest two",
        "suggest some",
        "any ideas for",
        "ideas for our",
        "ideas for a",
        "twee ideeën",
        "twee idees",
        "enige idees",
        "wat kunnen we doen",
        "wat kan ons doen",
    ]);
    let suggested = match request {
        Help::Explore { theme } => Some(*theme),
        _ => None,
    };
    if !ask && suggested.is_none() && !(d.explore.is_some() && theme(line).is_some() && line.prices.is_empty()) {
        return Ok(None);
    }
    let today = amsterdam_now()?.date();
    let mut plan = Ideas {
        theme: theme(line)
            .or(suggested)
            .or_else(|| lines.iter().rev().find_map(theme))
            .or_else(|| d.explore.as_ref().map(|p| p.theme))
            .unwrap_or(Theme::Together),
        limit: d.explore.as_ref().and_then(|p| p.limit),
        free: false,
        window: d.explore.as_ref().and_then(|p| p.window.clone()),
    };
    for part in lines.iter().filter(|l| l.clear) {
        if let Some(search) = slots::Search::activity(part, today) {
            plan.window = Some(search);
        }
        if !part.prices.is_empty() || part.uncertain {
            let [p] = part.prices.as_slice() else {
                return Ok(Some(costs::unknown(lang)));
            };
            if part.uncertain || !price(p.cents) {
                return Ok(Some(costs::unknown(lang)));
            }
            let strict = part.has(&["below", "under ", "less than", "onder ", "minder dan", "minder as"]);
            if plan
                .limit
                .is_none_or(|(v, s)| p.cents - i64::from(strict) <= v - i64::from(s))
            {
                plan.limit = Some((p.cents, strict))
            }
        }
    }
    let ledger = ledger::read(scope).await?;
    let safe = ledger
        .purchase(1, None)
        .ok()
        .filter(|p| !p.at_risk)
        .and_then(|p| p.maximum);
    let mut parts = vec![];
    if let Some(search) = &plan.window {
        let answer = search
            .find(scope, lang)
            .await
            .map(|p| p.0)
            .unwrap_or_else(|_| unavailable_calendar(lang));
        parts.push(answer.text);
    }
    let max = plan
        .limit
        .map_or(i64::MAX, |(v, s)| v - i64::from(s))
        .min(safe.unwrap_or(0));
    if let Some((cap, strict)) = plan.limit {
        let value = lang.amount(cap);
        let kind = if strict {
            lang.pick("Under", "Onder", "Onder")
        } else {
            lang.pick("Up to", "Maximaal", "Hoogstens")
        };
        parts.push(say!(
            lang,
            "{kind} {value} for two.",
            "{kind} {value} voor twee.",
            "{kind} {value} vir twee."
        ));
    }
    plan.free = max < 100;
    for (i, (name, cap)) in options(plan.theme, lang, plan.free).iter().enumerate() {
        parts.push(format!("{}. {name} · {}", i + 1, lang.amount(max.min(*cap))));
    }
    parts.push(
        lang.pick(
            "These are spending suggestions for two. I haven’t checked venue prices.",
            "Dit zijn voorgestelde budgetten voor twee. Ik heb geen prijzen opgevraagd.",
            "Dit is voorgestelde perke vir twee. Ek het nie pryse nagegaan nie.",
        )
        .into(),
    );
    plain(parts.join("\n"))
        .remember(Discussion {
            language: lang,
            explore: Some(plan),
            paused: d.pause_for(false),
            ..Default::default()
        })
        .map(Some)
}
