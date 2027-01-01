use laravel::{ai::Schema, time::civil::Date};
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Schema, Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    English,
    Dutch,
    Afrikaans,
}

// Format only the selected translation. Names and ledger figures stay local.
macro_rules! say {
    ($lang:expr, $en:literal, $nl:literal, $af:literal $(,)?) => {
        match $lang {
            $crate::household::language::Language::English => format!($en),
            $crate::household::language::Language::Dutch => format!($nl),
            $crate::household::language::Language::Afrikaans => format!($af),
        }
    };
}
pub(crate) use say;

impl Language {
    pub(crate) fn pick<T>(self, en: T, nl: T, af: T) -> T {
        match self {
            Self::English => en,
            Self::Dutch => nl,
            Self::Afrikaans => af,
        }
    }

    pub(crate) fn amount(self, cents: i64) -> String {
        let mut s = super::intake::euros(cents);
        let mut i = s.find('.').unwrap_or(s.len());
        if self != Language::English {
            s = s.replace('.', ",");
        }
        while i > "€".len() + 3 {
            i -= 3;
            s.insert(i, self.pick(',', '.', ' '));
        }
        if cents < 0 {
            s.insert(0, '−');
        }
        s
    }

    pub(crate) fn date(self, date: Date, fmt: &str) -> String {
        if self == Self::English {
            return date.strftime(fmt).to_string();
        }
        let day = date.weekday().to_monday_zero_offset() as usize;
        let month = (date.month() - 1) as usize;
        let (weekdays, months, short) = if self == Self::Dutch {
            (
                [
                    "maandag",
                    "dinsdag",
                    "woensdag",
                    "donderdag",
                    "vrijdag",
                    "zaterdag",
                    "zondag",
                ],
                [
                    "januari",
                    "februari",
                    "maart",
                    "april",
                    "mei",
                    "juni",
                    "juli",
                    "augustus",
                    "september",
                    "oktober",
                    "november",
                    "december",
                ],
                [
                    "jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec",
                ],
            )
        } else {
            (
                [
                    "Maandag",
                    "Dinsdag",
                    "Woensdag",
                    "Donderdag",
                    "Vrydag",
                    "Saterdag",
                    "Sondag",
                ],
                [
                    "Januarie",
                    "Februarie",
                    "Maart",
                    "April",
                    "Mei",
                    "Junie",
                    "Julie",
                    "Augustus",
                    "September",
                    "Oktober",
                    "November",
                    "Desember",
                ],
                [
                    "Jan", "Feb", "Mrt", "Apr", "Mei", "Jun", "Jul", "Aug", "Sep", "Okt", "Nov", "Des",
                ],
            )
        };
        let fmt = fmt
            .replace("%A", weekdays[day])
            .replace("%a", &weekdays[day][..2])
            .replace("%B", months[month])
            .replace("%b", short[month]);
        date.strftime(&fmt).to_string()
    }
}
