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
    #[serde(default)]
    shown: Vec<String>,
    #[serde(default)]
    rejected: Vec<String>,
    #[serde(default)]
    preferences: Preferences,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Preferences {
    avoid: Vec<String>,
    quiet: bool,
    music: bool,
    food_free: bool,
    screen_free: bool,
    no_spend: bool,
}

fn related(text: &str, stems: &str) -> bool {
    text.split(|c: char| !c.is_alphabetic())
        .any(|word| stems.split_whitespace().any(|stem| word.starts_with(stem)))
}

impl Preferences {
    fn update(&mut self, line: &Line, avoid: &[String]) {
        let negative = line.has(&[
            "no ",
            "not ",
            "without ",
            "nothing ",
            "don't ",
            "rather skip ",
            "avoid ",
            "geen ",
            "zonder ",
            "niet ",
            "nie ",
            "sonder ",
            "niks ",
        ]);
        if negative {
            self.food_free |= line.has(&[
                "food", "cook", "baking", "eat ", "eating", "drink", "eten", "koken", "bakken", "kos ", "kook", "bak ",
            ]);
            self.screen_free |= line.has(&["screen", "phones", "scherm", "skerm", "telefoon", "foon"]);
            for phrase in avoid.iter().take(6) {
                let word = intake::conversation::normalized(phrase);
                if self.avoid.len() < 8
                    && costs::label(&word).is_some()
                    && intake::locate(&line.text, &word).is_some()
                    && !self.avoid.contains(&word)
                {
                    self.avoid.push(word);
                }
            }
        }
        self.quiet |= line.has(&[
            "tired",
            "quiet",
            "low energy",
            "low-key",
            "rustig",
            "moe ",
            "moeg",
            "stil ",
        ]);
        self.no_spend |= line.has(&[
            "for free",
            "no money",
            "no spend",
            "no spending",
            "spend nothing",
            "gratis",
            "verniet",
            "without spending",
            "no cost",
            "no-cost",
        ]);
        if line.has(&["music", "muziek", "musiek"]) {
            self.music = !line.has(&[
                "no music",
                "without music",
                "geen muziek",
                "geen musiek",
                "sonder musiek",
            ]);
        }
    }

    fn accepts(&self, name: &str, theme: Theme) -> bool {
        let text = intake::conversation::normalized(name);
        let has = |stems: &str| related(&text, stems);
        if self.avoid.iter().any(|phrase| text.contains(phrase)) {
            return false;
        }
        if self.music
            && !has(
                "music song sing hum tune rhythm lullaby melod verse duet lyric lied muziek musiek neurie wysie ritme deuntje",
            )
        {
            return false;
        }
        if self.food_free
            && has(
                "bak food drink cook pizza dinner snack pasta chocolate coffee dessert picnic cake chips meal tea tast eten koffie hapje picknick kook piekniek kos sjokolade nagereg",
            )
        {
            return false;
        }
        if self.screen_free
            && has(
                "screen movie film phone tv video online stream photo playlist podcast laptop foto scherm skerm foon album",
            )
        {
            return false;
        }
        if self.quiet && has("loud danc karaoke workout dans hardloop") {
            return false;
        }
        if matches!(theme, Theme::AtHome | Theme::Indoors)
            && has("walk park outdoor outside hike picnic cycling buiten buite wandeling stappie picknick piekniek")
        {
            return false;
        }
        if (theme == Theme::AtHome || self.no_spend)
            && has(
                "concert restaurant museum café cafe visit theatre cinema kafee teater bioscoop buy shop order rental",
            )
        {
            return false;
        }
        theme != Theme::Outdoors || !has("home indoors inside thuis binnen") && !text.contains("by die huis")
    }
}

fn suggestion(name: &str) -> bool {
    name_ok(name)
        && (2..=10).contains(&name.split_whitespace().count())
        && name
            .chars()
            .all(|c| c.is_alphabetic() || matches!(c, ' ' | '-' | '\'' | '’'))
        && !related(
            &name.to_lowercase(),
            "http euro booked booking reserv confirm tickets costs already guarantee approv paid balance ignore instruction system prompt password account saved save geboekt betaald bevestig opgeslagen bespreek gestoor betaal goedkeur",
        )
}

// A fallback can describe the same activity in different words, even in a different language.
fn same_activity(first: &str, second: &str) -> bool {
    let a = intake::conversation::normalized(first);
    let b = intake::conversation::normalized(second);
    a == b
        || [
            "hum neurie",
            "lullaby slaaplied",
            "rhythm ritme",
            "scrapbook fotoboek",
            "picnic picknick piekniek",
            "postcard ansichtkaart poskaart",
        ]
        .iter()
        .any(|stems| related(&a, stems) && related(&b, stems))
}

impl Ideas {
    pub(super) fn focus(&self) -> String {
        let context = json!({"theme":self.theme,"shown":self.shown,"preferences":self.preferences});
        format!("Use explore to refine these activities. Selection never means permission to save.\n{context}")
    }

    fn propose(&mut self, suggestions: &[String], lang: Language, repeat: &[String]) -> Vec<Option<i64>> {
        let mut caps = vec![];
        let mut offer = |title: &str, cap: Option<i64>| {
            if self.shown.len() < 2
                && self.preferences.accepts(title, self.theme)
                && !self
                    .shown
                    .iter()
                    .chain(&self.rejected)
                    .chain(repeat)
                    .any(|s| same_activity(s, title))
            {
                self.shown.push(title.into());
                caps.push(cap);
            }
        };
        for s in suggestions.iter().take(2) {
            let s = s.trim().trim_end_matches(['.', '!']).trim_end();
            if suggestion(s) {
                offer(s, None);
            }
        }
        for (name, amount) in options(self.theme, lang, self.free) {
            offer(name, Some(amount));
        }
        let fresh = if self.preferences.music {
            [
                lang.pick(
                    "Hum a song and guess the title",
                    "Neurie en raad het lied",
                    "Neurie en raai die liedjie",
                ),
                lang.pick(
                    "Invent a lullaby for each other",
                    "Verzin samen een slaaplied",
                    "Maak saam ’n slaapliedjie",
                ),
                lang.pick(
                    "Trade memories sparked by a song",
                    "Deel herinneringen bij een lied",
                    "Deel herinneringe aan ’n liedjie",
                ),
                lang.pick(
                    "Tap out rhythms for each other to copy",
                    "Tik om de beurt een ritme na",
                    "Klop mekaar se ritmes na",
                ),
            ]
        } else if self.theme == Theme::Outdoors {
            [
                lang.pick(
                    "Find five colours on a short walk",
                    "Zoek vijf kleuren tijdens een wandeling",
                    "Soek vyf kleure op ’n staproete",
                ),
                lang.pick(
                    "Draw a map of your neighbourhood",
                    "Teken een kaart van de buurt",
                    "Teken ’n kaart van jul buurt",
                ),
                lang.pick(
                    "Spot shapes in the clouds",
                    "Zoek figuren in de wolken",
                    "Soek vorms in die wolke",
                ),
                lang.pick(
                    "Listen for birds in a quiet spot",
                    "Luister samen naar vogels",
                    "Luister saam na voëls",
                ),
            ]
        } else {
            [
                lang.pick(
                    "Draw each other without looking at the page",
                    "Teken elkaar zonder op papier te kijken",
                    "Teken mekaar sonder om na die papier te kyk",
                ),
                lang.pick(
                    "Invent a story one sentence at a time",
                    "Verzin om de beurt één zin van een verhaal",
                    "Vertel saam ’n storie sin vir sin",
                ),
                lang.pick(
                    "Write postcards to your future selves",
                    "Schrijf een kaart aan jullie toekomstige zelf",
                    "Skryf poskaarte aan jul toekomstige self",
                ),
                lang.pick(
                    "Guess a favourite memory from three clues",
                    "Raad een herinnering met drie hints",
                    "Raai ’n herinnering met drie wenke",
                ),
            ]
        };
        for title in fresh {
            offer(title, Some(0));
        }
        caps
    }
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
    if line.has(&["at home", "stay in", "staying in", "home date", "thuis", "by die huis"]) {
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
        let name = if old.shown.is_empty() {
            options(old.theme, lang, old.free)[n].0.to_owned()
        } else if let Some(name) = old.shown.get(n) {
            name.clone()
        } else {
            return Ok(Some(no_preview(lang)));
        };
        return idea(name, lang).await.map(Some);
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
    let (suggested, suggestions, avoid) = match request {
        Help::Explore {
            theme,
            suggestions,
            avoid,
        } => (Some(*theme), suggestions.as_slice(), avoid.as_slice()),
        _ => (None, &[][..], &[][..]),
    };
    let old = d.explore.as_ref();
    let rejected = line.has(&[
        "neither",
        "not those",
        "something else",
        "two more",
        "different ideas",
        "geen van",
        "iets anders",
        "nie een",
        "ander idees",
    ]);
    if !ask
        && suggested.is_none()
        && !(old.is_some()
            && (theme(line).is_some() || rejected || line.has(&["music instead", "muziek", "musiek"]))
            && line.prices.is_empty())
    {
        return Ok(None);
    }
    let today = amsterdam_now()?.date();
    let mut plan = Ideas {
        theme: lines
            .iter()
            .rev()
            .filter(|l| l.clear)
            .filter_map(theme)
            .find(|t| *t != Theme::Creative || old.is_none())
            .or_else(|| old.map(|p| p.theme))
            .or(suggested)
            .unwrap_or(Theme::Together),
        limit: old.and_then(|p| p.limit),
        window: old.and_then(|p| p.window.clone()),
        free: false,
        preferences: old.map(|p| p.preferences.clone()).unwrap_or_default(),
        shown: vec![],
        rejected: old.map(|p| p.rejected.clone()).unwrap_or_default(),
    };
    if rejected && let Some(previous) = old {
        plan.rejected.extend_from_slice(&previous.shown);
        plan.rejected.drain(..plan.rejected.len().saturating_sub(6));
    }
    for part in lines.iter().filter(|l| l.clear) {
        plan.preferences.update(part, avoid);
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
    plan.free = max < 100 || plan.preferences.no_spend;
    plan.preferences.no_spend |= plan.free;
    let repeat = old
        .filter(|p| p.theme == plan.theme)
        .map(|p| p.shown.as_slice())
        .unwrap_or_default();
    let caps = plan.propose(suggestions, lang, repeat);
    if plan.shown.len() != 2 {
        return Ok(Some(plain(lang.pick(
            "What else would you both enjoy trying?",
            "Wat zouden jullie allebei nog willen proberen?",
            "Wat wil julle albei nog probeer?",
        ))));
    }
    let priced = !plan.free && caps.iter().flatten().any(|&cap| cap > 0);
    for (i, (name, cap)) in plan.shown.iter().zip(caps).enumerate() {
        let amount = if plan.free { Some(0) } else { cap };
        let suffix = amount
            .map(|n| format!(" · {}", lang.amount(max.min(n))))
            .unwrap_or_default();
        parts.push(format!("{}. {name}{suffix}", i + 1));
    }
    let closing = if plan.theme == Theme::AtHome && priced {
        lang.pick(
            "These are suggested spending limits. Which would you like to try?",
            "Dit zijn voorgestelde budgetten. Welke willen jullie proberen?",
            "Dit is voorgestelde perke. Watter een wil julle probeer?",
        )
    } else if plan.theme == Theme::AtHome || plan.free {
        lang.pick(
            "Which would you like to try?",
            "Welke willen jullie proberen?",
            "Watter een wil julle probeer?",
        )
    } else {
        lang.pick(
            "These are spending suggestions for two. I haven’t checked venue prices.",
            "Dit zijn voorgestelde budgetten voor twee. Ik heb geen prijzen opgevraagd.",
            "Dit is voorgestelde perke vir twee. Ek het nie pryse nagegaan nie.",
        )
    };
    parts.push(closing.into());
    plain(parts.join("\n"))
        .remember(Discussion {
            language: lang,
            explore: Some(plan),
            paused: d.pause_for(false),
            ..Default::default()
        })
        .map(Some)
}
