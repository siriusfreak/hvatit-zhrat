//! The order of the stack of «Нашлось» (DESIGN.md §9.12 «Порядок»), free of gpui.
//!
//! What can be saved comes first, by the day rules of [`arrange`] (newest day first, the day by its time); then what
//! waits for the person (an answer, a failed draft), then what has no calories (receipts, «не еда»). Drafts on their
//! way (the AI, the queue, the network) are no cards while there is anything to decide: they are the slim line over
//! the deck. With nothing to decide they are the deck.
//!
//! The card on top stays on top: a new draft goes under it, also one that would come first. It leaves when the
//! person decides, puts it off («Потом», a tap on the card under it) or looks for another draft ([`Deck::focus`]).

use jiff::civil::Date;

use crate::model::draft::{Draft, Status, arrange};

#[derive(Clone, Debug, Default)]
pub struct Deck {
    front: Option<i64>,
    /// Put off, in the order they were.
    later: Vec<i64>,
}

/// The deck of one frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Laid {
    /// Top first.
    pub cards: Vec<Draft>,
    /// The line over the deck.
    pub flight: Vec<Draft>,
}

/// Waits for the AI, the queue or the network; nothing to decide about it yet.
pub fn on_its_way(d: &Draft) -> bool {
    d.status.in_flight()
        || (d.proposal.is_none() && matches!(d.status, Status::Ready | Status::Edit { .. }))
}

fn rank(d: &Draft) -> u8 {
    match d.status {
        Status::Ready | Status::Edit { .. } => 0,
        Status::NeedsAnswer | Status::Failed => 1,
        _ => 2,
    }
}

impl Deck {
    /// Draft `id` to the top: the person came for it (from «Сегодня», a notification, S16), or it came back.
    pub fn focus(&mut self, id: i64) {
        self.later.retain(|x| *x != id);
        self.front = Some(id);
    }

    /// Draft `id` goes under all the others.
    pub fn put_off(&mut self, id: i64) {
        self.later.retain(|x| *x != id);
        self.later.push(id);
        if self.front == Some(id) {
            self.front = None;
        }
    }

    /// The person was away: the order starts anew.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn lay(&mut self, drafts: &[Draft], today: Date) -> Laid {
        self.later.retain(|id| drafts.iter().any(|d| d.id == *id));
        if self
            .front
            .is_some_and(|f| !drafts.iter().any(|d| d.id == f))
        {
            self.front = None;
        }
        let ordered: Vec<Draft> = arrange(drafts, today)
            .into_iter()
            .flat_map(|s| s.drafts)
            .collect();
        // A draft the person sent back to the AI from the top of the deck is watched there.
        let (mut flight, mut cards): (Vec<Draft>, Vec<Draft>) = ordered
            .into_iter()
            .partition(|d| on_its_way(d) && self.front != Some(d.id));
        cards.sort_by_key(rank);
        if cards.is_empty() {
            cards = std::mem::take(&mut flight);
        }
        cards.sort_by_key(|d| {
            let put_off = self.later.iter().position(|x| *x == d.id);
            (self.front != Some(d.id), put_off.map_or(0, |i| i + 1))
        });
        if self.front.is_none() {
            self.front = cards.first().filter(|d| !on_its_way(d)).map(|d| d.id);
        }
        Laid { cards, flight }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock;

    fn ids(v: &[Draft]) -> Vec<i64> {
        v.iter().map(|d| d.id).collect()
    }

    fn lay(deck: &mut Deck, v: &[Draft]) -> (Vec<i64>, Vec<i64>) {
        let l = deck.lay(v, mock::TODAY);
        (ids(&l.cards), ids(&l.flight))
    }

    #[test]
    fn what_can_be_saved_comes_first_and_the_way_is_a_line() {
        let all = [
            mock::receipt(),
            mock::mug_needs_answer(),
            mock::eclair_processing(),
            mock::lunch(),
            mock::dinner_failed(),
            mock::not_food(),
            mock::syrniki(),
            mock::dinner_collecting(),
        ];
        let (cards, flight) = lay(&mut Deck::default(), &all);
        assert_eq!(
            cards,
            [101, 102, 104, 105, 108, 109],
            "ready by time, then answers and failures, then receipts"
        );
        assert_eq!(flight, [103, 106]);
    }

    #[test]
    fn with_nothing_to_decide_the_way_is_the_deck() {
        let mut deck = Deck::default();
        let way = [mock::eclair_processing(), mock::dinner_collecting()];
        assert_eq!(lay(&mut deck, &way), (vec![103, 106], vec![]));
        // …and does not hold the top once a draft is ready.
        let mut now = way.to_vec();
        now.push(mock::lunch());
        assert_eq!(lay(&mut deck, &now), (vec![102], vec![103, 106]));
    }

    #[test]
    fn the_top_card_stays_under_the_eyes() {
        let mut deck = Deck::default();
        assert_eq!(lay(&mut deck, &[mock::lunch()]).0, [102]);
        // Breakfast comes first by the rules, but the lunch is being looked at.
        let two = [mock::syrniki(), mock::lunch()];
        assert_eq!(lay(&mut deck, &two).0, [102, 101]);
        // An answer sent it back to the AI: it is watched on top.
        let mut again = two.to_vec();
        again[1].status = Status::Processing {
            status_line: "…".into(),
            eta_s: 20,
        };
        assert_eq!(lay(&mut deck, &again), (vec![102, 101], vec![]));
        // Decided: the next one.
        assert_eq!(lay(&mut deck, &[mock::syrniki()]).0, [101]);
        // Away and back: by the rules again.
        deck.focus(102);
        deck.reset();
        assert_eq!(lay(&mut deck, &two).0, [101, 102]);
    }

    #[test]
    fn put_off_goes_under_the_others_and_focus_brings_up() {
        let mut deck = Deck::default();
        let all = [mock::syrniki(), mock::lunch(), mock::mug_needs_answer()];
        assert_eq!(lay(&mut deck, &all).0, [101, 102, 104]);
        deck.put_off(101);
        assert_eq!(lay(&mut deck, &all).0, [102, 104, 101]);
        deck.put_off(102);
        assert_eq!(lay(&mut deck, &all).0, [104, 101, 102]);
        deck.put_off(104);
        assert_eq!(lay(&mut deck, &all).0, [101, 102, 104], "round again");
        // From a notification, from «Сегодня», «Вернуть».
        deck.focus(104);
        assert_eq!(lay(&mut deck, &all).0, [104, 101, 102]);
        // One the AI still looks at, too.
        let mut busy = all.to_vec();
        busy.push(mock::eclair_processing());
        deck.focus(103);
        assert_eq!(lay(&mut deck, &busy), (vec![103, 104, 101, 102], vec![]));
        // A draft that is not there (any more) changes nothing.
        deck.focus(999);
        assert_eq!(lay(&mut deck, &all).0, [104, 101, 102]);
    }
}
