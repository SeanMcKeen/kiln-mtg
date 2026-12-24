//! Shared card counters let a partition reader discard raw per-game facts
//! after folding them, while preserving the old report's selection and seeds.
use super::*;
use std::sync::atomic::AtomicBool;
#[derive(Debug)]
struct DeckState {
    id: String,
    present: bool,
    games: u64,
    wins: u64,
    cards: BTreeMap<String, CardAcc>,
}
#[derive(Debug)]
pub struct PerCardAccumulator<'a> {
    spec: &'a Spec,
    config: &'a str,
    decks: Vec<DeckState>,
    by_name: BTreeMap<String, Vec<usize>>,
}
impl<'a> PerCardAccumulator<'a> {
    pub fn new(spec: &'a Spec, config: &'a str) -> Self {
        let decks: Vec<DeckState> = spec
            .decks
            .iter()
            .map(|d| d.id.clone())
            .chain(spec.variants.keys().cloned())
            .filter(|name| {
                spec.metrics.per_card.decks.is_empty() || spec.metrics.per_card.decks.contains(name)
            })
            .map(|id| DeckState {
                id,
                present: false,
                games: 0,
                wins: 0,
                cards: BTreeMap::new(),
            })
            .collect();
        let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for (index, deck) in decks.iter().enumerate() {
            by_name.entry(deck.id.clone()).or_default().push(index);
        }
        Self {
            spec,
            config,
            decks,
            by_name,
        }
    }
    pub fn observe(
        &mut self,
        record: &GameRecord,
        cancel: &AtomicBool,
    ) -> Result<(), ExperimentError> {
        super::super::control::check(cancel)?;
        if record.config != self.config {
            return Err(ExperimentError::Run(
                "card observations crossed configurations".into(),
            ));
        }
        for (seat, name) in record.seats.iter().enumerate() {
            // Legacy per-deck facts use the first seat when labels repeat.
            if record.seats[..seat].contains(name) {
                continue;
            }
            let Some(indices) = self.by_name.get(name) else {
                continue;
            };
            for index in indices {
                let deck = &mut self.decks[*index];
                deck.present = true;
                if record.outcome == Outcome::Capped {
                    continue;
                }
                let Some(facts) = record
                    .cards
                    .iter()
                    .flatten()
                    .find(|c| c.seat == seat)
                    .map(|c| &c.cards)
                else {
                    continue;
                };
                let won = record.winner == Some(seat);
                deck.games += 1;
                deck.wins += u64::from(won);
                for (offset, fact) in facts.iter().enumerate() {
                    if offset % 128 == 0 {
                        super::super::control::check(cancel)?;
                    }
                    let a = deck.cards.entry(fact.name.clone()).or_default();
                    a.seen += 1;
                    a.seen_wins += u64::from(won);
                    if fact.seen == 0 {
                        a.oh += 1;
                        a.oh_wins += u64::from(won);
                    }
                    if let Some(turn) = fact.cast {
                        a.cast += 1;
                        a.cast_wins += u64::from(won);
                        a.cast_turns.push(own_turn(turn, seat, record.seats.len()));
                    }
                }
            }
        }
        Ok(())
    }
    pub fn finish(self, cancel: &AtomicBool) -> Result<PerCardReport, ExperimentError> {
        super::super::control::check(cancel)?;
        let spec = self.spec;
        let config = self.config;
        let pc = &spec.metrics.per_card;
        drop(self.by_name);
        let mut decks_out = Vec::new();
        for state in self.decks {
            super::super::control::check(cancel)?;
            if !state.present {
                continue;
            }
            let DeckState {
                id: d,
                games,
                wins,
                cards: acc,
                ..
            } = state;
            let mut cards: Vec<CardStats> = acc
                .into_iter()
                .map(|(name, a)| {
                    if a.seen > games
                        || a.seen_wins > wins
                        || a.seen_wins > a.seen
                        || a.cast > a.seen
                        || a.cast_wins > a.cast
                        || a.oh > a.seen
                        || a.oh_wins > a.oh
                    {
                        return Err(ExperimentError::Run(
                            "card statistics contain inconsistent observation counts".into(),
                        ));
                    }
                    let enough = a.seen >= pc.min_samples;
                    let (unseen, unseen_wins) = (games - a.seen, wins - a.seen_wins);
                    let gih = rate(a.seen_wins, a.seen);
                    let iwd = (enough && unseen > 0)
                        .then(|| r4(gih.rate - unseen_wins as f64 / unseen as f64));
                    super::super::control::check(cancel)?;
                    Ok(CardStats {
                        seen: rate(a.seen, games),
                        cast: rate(a.cast, a.seen),
                        gih_wr: enough.then_some(gih),
                        oh_wr: (enough && a.oh > 0).then(|| rate(a.oh_wins, a.oh)),
                        iwd,
                        // Filled below from p-values across the deck's cards.
                        iwd_q: iwd
                            .map(|_| two_proportion_p(a.seen_wins, a.seen, unseen_wins, unseen)),
                        cast_wr: (enough && a.cast > 0).then(|| rate(a.cast_wins, a.cast)),
                        first_cast_turn: (!a.cast_turns.is_empty())
                            .then(|| {
                                distribution(
                                    a.cast_turns,
                                    label_seed(spec.seed, &format!("{config}/{d}/{name}")),
                                    cancel,
                                )
                            })
                            .transpose()?,
                        dead: rate(a.seen - a.cast, a.seen),
                        name,
                    })
                })
                .collect::<Result<_, ExperimentError>>()?;
            // Benjamini–Hochberg across the cards with enough samples.
            let ps: Vec<f64> = cards.iter().filter_map(|c| c.iwd_q).collect();
            let qs = benjamini_hochberg(&ps);
            let mut qi = qs.into_iter();
            for c in &mut cards {
                if c.iwd_q.is_some() {
                    c.iwd_q = qi.next().map(r4);
                }
            }
            cards.sort_by(|a, b| b.seen.k.cmp(&a.seen.k).then(a.name.cmp(&b.name)));

            decks_out.push(DeckCards {
                deck: d,
                games,
                cards,
            });
        }
        Ok(PerCardReport {note:"correlational: long games see more cards, and tutors and wheels bias what's seen; use mode: ab for causal answers".into(),decks:decks_out})
    }
}
