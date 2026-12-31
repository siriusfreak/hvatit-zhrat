//! What «Что приготовить» reads: the remainder of today's norm and the week's purchases (`GetRecipeContext`), the
//! thread of asks and answers, and an answer's text as the screen draws it. The server sends the model's answer
//! as plain text (`views.PlainText`): blocks split by blank lines, headings and bold words in `**…**`, list items
//! after «• », «– » or «1. », table rows as «Обед · 439 · 50 · 24 · 5».

use crate::{fmt, stores::Intent};

/// `GetRecipeContext`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RecipeContext {
    /// The person has a norm (without one there is no remainder to cook for).
    pub targets_set: bool,
    pub kcal: i64,
    pub protein: i64,
    pub fat: i64,
    pub carbs: i64,
    pub fiber: i64,
    /// Edible names bought in the last 7 days, newest first (≤ 20).
    pub purchases: Vec<String>,
}

impl RecipeContext {
    /// Something is left to cook for.
    pub fn has_room(&self) -> bool {
        self.targets_set && self.kcal > 0
    }

    /// The overline: «осталось 905 ккал».
    pub fn overline(&self) -> String {
        let kcal = fmt::kcal(self.kcal as f64);
        tf!("осталось {kcal}", "{kcal} left")
    }

    /// Under it: «Б 85 · Ж 17 · У 139 г».
    pub fn macros_line(&self) -> String {
        let (p, f, c) = (
            fmt::int(self.protein.max(0)),
            fmt::int(self.fat.max(0)),
            fmt::int(self.carbs.max(0)),
        );
        let g = fmt::units::g();
        tf!(
            "Б {p} · Ж {f} · У {c}\u{00A0}{g}",
            "P {p} · F {f} · C {c}\u{00A0}{g}"
        )
    }

    /// The purchases under «Из купленного»: the first few names, «и ещё 7».
    pub fn purchases_line(&self, shown: usize) -> String {
        let names: Vec<String> = self
            .purchases
            .iter()
            .take(shown)
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .collect();
        let mut s = names.join(", ");
        let more = self.purchases.len().saturating_sub(names.len());
        if more > 0 {
            let more = fmt::int(more as i64);
            s.push_str(&tf!(" и ещё {more}", " and {more} more"));
        }
        s
    }
}

/// One ask of the thread and the AI's answer to it.
#[derive(Clone, Debug, PartialEq)]
pub struct Turn {
    /// What the person wrote or said («творог, яйца, кабачок»), or «Из того, что купил».
    pub said: String,
    /// Said by voice: its length in seconds (the bubble's «голосом · 0:03»).
    pub voice: Option<u32>,
    /// The answer; None while the AI thinks.
    pub answer: Option<String>,
}

/// The thread of «Что приготовить»: the opening ask (what is at home, or «из купленного»), the answers, the
/// follow-ups. `SuggestRecipe` keeps nothing on the server, so every follow-up repeats the opening ask and carries
/// the previous answer. One ask at a time.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Thread {
    pub turns: Vec<Turn>,
    /// What to cook from (`pantry`) and whether from the purchases.
    opening: Option<(String, bool)>,
    /// The server's words when an ask failed («Дневная норма на сегодня уже исчерпана…»).
    pub error: Option<String>,
}

impl Thread {
    /// The AI is answering the last ask.
    pub fn thinking(&self) -> bool {
        self.turns.last().is_some_and(|t| t.answer.is_none())
    }

    /// An answer is on screen: the composer asks for a follow-up.
    pub fn answered_once(&self) -> bool {
        self.turns.iter().any(|t| t.answer.is_some())
    }

    /// The composer: the opening ask, or a follow-up once an answer is on screen; None while the AI thinks.
    pub fn say(&mut self, text: &str, voice: Option<u32>) -> Option<Intent> {
        let text = text.trim().to_string();
        if text.is_empty() || self.thinking() {
            return None;
        }
        if !self.answered_once() {
            return Some(self.start(text.clone(), false, text, voice));
        }
        let previous = self
            .turns
            .iter()
            .rev()
            .find_map(|t| t.answer.clone())
            .unwrap_or_default();
        let (pantry, use_purchases) = self.opening.clone().unwrap_or_default();
        self.turns.push(Turn {
            said: text.clone(),
            voice,
            answer: None,
        });
        self.error = None;
        Some(Intent::SuggestRecipe {
            pantry,
            use_purchases,
            follow_up: text,
            previous,
        })
    }

    /// «Из купленного»: the week's purchases are what to cook from (`said` is the person's bubble).
    pub fn from_purchases(&mut self, said: &str) -> Option<Intent> {
        if self.thinking() {
            return None;
        }
        Some(self.start(String::new(), true, said.to_string(), None))
    }

    fn start(
        &mut self,
        pantry: String,
        use_purchases: bool,
        said: String,
        voice: Option<u32>,
    ) -> Intent {
        self.turns = vec![Turn {
            said,
            voice,
            answer: None,
        }];
        self.opening = Some((pantry.clone(), use_purchases));
        self.error = None;
        Intent::SuggestRecipe {
            pantry,
            use_purchases,
            follow_up: String::new(),
            previous: String::new(),
        }
    }

    /// The AI's answer to the last ask.
    pub fn answered(&mut self, text: String) {
        if let Some(t) = self.turns.last_mut().filter(|t| t.answer.is_none()) {
            t.answer = Some(text);
        }
    }

    /// The ask got no answer: it leaves the thread (an answer before it stays and can still be followed up), the
    /// reason shows under it.
    pub fn failed(&mut self, message: String) {
        if self.thinking() {
            self.turns.pop();
        }
        if self.turns.is_empty() {
            self.opening = None;
        }
        self.error = Some(message);
    }

    /// «Другой запрос»: nothing left, the composer asks what is at home again.
    pub fn restart(&mut self) {
        if !self.thinking() {
            *self = Thread::default();
        }
    }

    /// The gallery's thread: these turns after the opening ask «`pantry`».
    pub fn staged(pantry: &str, turns: Vec<Turn>) -> Self {
        Thread {
            turns,
            opening: Some((pantry.to_string(), false)),
            error: None,
        }
    }
}

/// A piece of a line: bold or not.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub text: String,
    pub bold: bool,
}

/// One line of an answer as the screen draws it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    /// A line that is bold as a whole: a meal's heading («Ужин ~19:00 — Творожная запеканка»).
    Heading(String),
    /// A list item: its marker («•», «2.») and its text.
    Item { marker: String, spans: Vec<Span> },
    /// Any other line.
    Line(Vec<Span>),
    /// The space between two blocks of the text.
    Gap,
}

/// The pieces of a line split at its `**` marks; an unpaired mark is dropped.
pub fn spans(line: &str) -> Vec<Span> {
    let mut out: Vec<Span> = vec![];
    let parts: Vec<&str> = line.split("**").collect();
    let paired = parts.len() % 2 == 1;
    for (i, part) in parts.iter().enumerate() {
        if part.is_empty() {
            continue;
        }
        // The last piece after an unpaired mark is plain text.
        let bold = i % 2 == 1 && (paired || i + 1 < parts.len());
        match out.last_mut() {
            Some(last) if last.bold == bold => last.text.push_str(part),
            _ => out.push(Span {
                text: (*part).to_string(),
                bold,
            }),
        }
    }
    out
}

/// Pictographs and their joiners: the app's texts carry none (DESIGN.md §13.1), the model's 🛒 included.
fn without_emoji(s: &str) -> String {
    let kept: String = s
        .chars()
        .filter(|c| {
            let u = *c as u32;
            !((0x1F000..=0x1FAFF).contains(&u)
                || (0x2600..=0x27BF).contains(&u)
                || (0x2B00..=0x2BFF).contains(&u)
                || (0xFE00..=0xFE0F).contains(&u)
                || u == 0x200D
                || u == 0x20E3)
        })
        .collect();
    kept.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// An answer's text as blocks: one per line, a [`Block::Gap`] between paragraphs (never first, last or twice).
pub fn blocks(text: &str) -> Vec<Block> {
    let mut out: Vec<Block> = vec![];
    for raw in text.lines() {
        let line = without_emoji(raw);
        if line.is_empty() {
            if !matches!(out.last(), None | Some(Block::Gap)) {
                out.push(Block::Gap);
            }
            continue;
        }
        let sp = spans(&line);
        if sp.len() == 1 && sp[0].bold {
            out.push(Block::Heading(sp[0].text.trim().to_string()));
            continue;
        }
        if let Some((marker, rest)) = list_marker(&line) {
            out.push(Block::Item {
                marker,
                spans: spans(rest),
            });
            continue;
        }
        out.push(Block::Line(sp));
    }
    while matches!(out.last(), Some(Block::Gap)) {
        out.pop();
    }
    out
}

/// «• текст», «– текст», «- текст», «12. текст»: the marker and the rest.
fn list_marker(line: &str) -> Option<(String, &str)> {
    for m in ["• ", "– ", "- "] {
        if let Some(rest) = line.strip_prefix(m) {
            return Some(("•".into(), rest.trim_start()));
        }
    }
    let digits = line.chars().take_while(|c| c.is_ascii_digit()).count();
    if (1..=2).contains(&digits) {
        let rest = &line[digits..];
        if let Some(rest) = rest.strip_prefix(". ") {
            return Some((format!("{}.", &line[..digits]), rest.trim_start()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::{Locale, with_locale};

    fn plain(s: &str) -> Span {
        Span {
            text: s.into(),
            bold: false,
        }
    }

    fn bold(s: &str) -> Span {
        Span {
            text: s.into(),
            bold: true,
        }
    }

    /// The server's plain text of the recipe format (`internal/views/text_test.go`, `TestPlainTextRecipe`).
    #[test]
    fn the_servers_recipe_text_reads_as_blocks() {
        let text = "**Обед ~14:00 — Курица с булгуром**\n\n• Куриное филе — 150 г\n• Булгур — 60 г\n\n\
                    Приготовление\n\n1. Отварить булгур.\n2. Обжарить филе & подать.\n\n\
                    **~439 ккал** · Б 50 · Ж 24 · У 5\n\nПриём · ккал\n**Итого** · 439\n\n🛒 **Докупить:** лимон";
        let b = blocks(text);
        assert_eq!(
            b,
            vec![
                Block::Heading("Обед ~14:00 — Курица с булгуром".into()),
                Block::Gap,
                Block::Item {
                    marker: "•".into(),
                    spans: vec![plain("Куриное филе — 150 г")]
                },
                Block::Item {
                    marker: "•".into(),
                    spans: vec![plain("Булгур — 60 г")]
                },
                Block::Gap,
                Block::Line(vec![plain("Приготовление")]),
                Block::Gap,
                Block::Item {
                    marker: "1.".into(),
                    spans: vec![plain("Отварить булгур.")]
                },
                Block::Item {
                    marker: "2.".into(),
                    spans: vec![plain("Обжарить филе & подать.")]
                },
                Block::Gap,
                Block::Line(vec![bold("~439 ккал"), plain(" · Б 50 · Ж 24 · У 5")]),
                Block::Gap,
                Block::Line(vec![plain("Приём · ккал")]),
                Block::Line(vec![bold("Итого"), plain(" · 439")]),
                Block::Gap,
                Block::Line(vec![bold("Докупить:"), plain(" лимон")]),
            ]
        );
    }

    #[test]
    fn stray_marks_and_blank_lines_do_not_break_the_text() {
        assert_eq!(spans("a **b"), vec![plain("a b")]);
        assert_eq!(
            spans("**a** b **c**"),
            vec![bold("a"), plain(" b "), bold("c")]
        );
        assert_eq!(spans("****"), vec![]);
        assert_eq!(
            blocks("\n\nодна строка\n\n\n"),
            vec![Block::Line(vec![plain("одна строка")])]
        );
        // A year or a weight at the start of a line is not a list item.
        assert_eq!(
            blocks("2026. год"),
            vec![Block::Line(vec![plain("2026. год")])]
        );
        assert_eq!(
            blocks("150 г творога"),
            vec![Block::Line(vec![plain("150 г творога")])]
        );
    }

    #[test]
    fn a_thread_repeats_its_opening_and_carries_the_last_answer() {
        let mut t = Thread::default();
        let first = t.say("творог, яйца", None);
        assert_eq!(
            first,
            Some(Intent::SuggestRecipe {
                pantry: "творог, яйца".into(),
                use_purchases: false,
                follow_up: String::new(),
                previous: String::new(),
            })
        );
        assert!(t.thinking());
        // One ask at a time.
        assert_eq!(t.say("ещё", None), None);
        assert_eq!(t.from_purchases("Из того, что купил"), None);
        t.answered("**Сырники**".into());
        assert_eq!(
            t.say("а без сахара?", Some(3)),
            Some(Intent::SuggestRecipe {
                pantry: "творог, яйца".into(),
                use_purchases: false,
                follow_up: "а без сахара?".into(),
                previous: "**Сырники**".into(),
            })
        );
        t.answered("**Сырники без сахара**".into());
        assert_eq!(t.turns.len(), 2);
        assert_eq!(t.turns[1].voice, Some(3));
        // The next follow-up carries the newest answer.
        assert!(matches!(
            t.say("на двоих", None),
            Some(Intent::SuggestRecipe { previous, .. }) if previous == "**Сырники без сахара**"
        ));
    }

    #[test]
    fn a_failed_ask_leaves_the_thread_with_the_servers_words() {
        let mut t = Thread::default();
        assert!(matches!(
            t.from_purchases("Из того, что купил"),
            Some(Intent::SuggestRecipe { use_purchases: true, ref pantry, .. }) if pantry.is_empty()
        ));
        t.failed("В чеках за неделю ничего съедобного не нашёл".into());
        assert!(t.turns.is_empty() && !t.thinking());
        assert_eq!(
            t.error.as_deref(),
            Some("В чеках за неделю ничего съедобного не нашёл")
        );
        // The next opening ask starts afresh and clears the reason.
        t.say("гречка", None);
        assert!(t.error.is_none());
        t.answered("Гречка с грибами".into());
        assert!(matches!(
            t.say("с мясом", None),
            Some(Intent::SuggestRecipe { pantry, follow_up, previous, use_purchases: false })
                if pantry == "гречка" && follow_up == "с мясом" && previous == "Гречка с грибами"
        ));
        t.failed("Сервер не ответил вовремя".into());
        // The answer stays and can still be followed up.
        assert_eq!(t.turns.len(), 1);
        assert!(t.answered_once());
        t.restart();
        assert_eq!(t, Thread::default());
        assert_eq!(t.say("   ", None), None);
    }

    #[test]
    fn the_remainder_and_the_purchases_read_in_both_languages() {
        let c = RecipeContext {
            targets_set: true,
            kcal: 905,
            protein: 85,
            fat: 17,
            carbs: 139,
            fiber: 17,
            purchases: vec!["Творог 5%".into(), "Яйца".into(), "Кабачок".into()],
        };
        assert!(c.has_room());
        with_locale(Locale::Ru, || {
            assert_eq!(c.overline(), "осталось 905\u{00A0}ккал");
            assert_eq!(c.macros_line(), "Б 85 · Ж 17 · У 139\u{00A0}г");
            assert_eq!(c.purchases_line(2), "Творог 5%, Яйца и ещё 1");
            assert_eq!(c.purchases_line(5), "Творог 5%, Яйца, Кабачок");
        });
        with_locale(Locale::En, || {
            assert_eq!(c.overline(), "905\u{00A0}kcal left");
            assert_eq!(c.macros_line(), "P 85 · F 17 · C 139\u{00A0}g");
            assert_eq!(c.purchases_line(2), "Творог 5%, Яйца and 1 more");
        });
        let used = RecipeContext {
            kcal: -40,
            ..c.clone()
        };
        assert!(!used.has_room());
        assert!(!RecipeContext::default().has_room());
    }
}
