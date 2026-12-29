//! Summarizes the params of one event type without knowing the game: numbers
//! become a distribution, text and booleans become counts, and an object of
//! numbers (such as the upgrades picked in a run) becomes a total per key.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

use crate::model::{Bucket, NameCount, NumberSummary, ParamSummary};

/// Fake events must not make the summary large.
const MAX_PARAMS: usize = 40;
const MAX_NAMES: usize = 1_000;
const MAX_NAME_CHARS: usize = 64;
const TOP: usize = 12;
const MAX_BUCKETS: f64 = 12.0;

#[derive(Debug, Default)]
pub struct Summary {
    events: usize,
    players: HashMap<String, u32>,
    params: BTreeMap<String, Param>,
}

#[derive(Debug, Default)]
struct Param {
    /// Each number with the index of its player.
    numbers: Vec<(f64, u32)>,
    texts: HashMap<String, f64>,
    parts: HashMap<String, f64>,
}

impl Summary {
    pub fn add(&mut self, player_id: String, params: &Value) {
        self.events += 1;
        let next = self.players.len() as u32;
        let player = *self.players.entry(player_id).or_insert(next);
        let Value::Object(params) = params else {
            return;
        };
        for (name, value) in params {
            if !self.params.contains_key(name) {
                if self.params.len() >= MAX_PARAMS {
                    continue;
                }
                self.params.insert(name.clone(), Param::default());
            }
            if let Some(param) = self.params.get_mut(name) {
                param.add(value, player);
            }
        }
    }

    pub fn events(&self) -> usize {
        self.events
    }

    pub fn finish(self) -> Vec<ParamSummary> {
        let params = self.params.into_iter().map(|(name, param)| ParamSummary {
            name,
            numbers: describe(param.numbers),
            values: top(param.texts),
            totals: top(param.parts),
        });
        params
            .filter(|p| p.numbers.is_some() || !p.values.is_empty() || !p.totals.is_empty())
            .collect()
    }
}

impl Param {
    fn add(&mut self, value: &Value, player: u32) {
        match value {
            Value::Number(number) => self.numbers.extend(number.as_f64().map(|n| (n, player))),
            Value::String(text) => count(&mut self.texts, text, 1.0),
            Value::Bool(yes) => count(&mut self.texts, if *yes { "true" } else { "false" }, 1.0),
            Value::Array(items) => {
                for text in items.iter().filter_map(Value::as_str) {
                    count(&mut self.texts, text, 1.0);
                }
            }
            Value::Object(parts) => {
                for (name, part) in parts {
                    if let Some(number) = part.as_f64() {
                        count(&mut self.parts, name, number);
                    }
                }
            }
            Value::Null => {}
        }
    }
}

fn count(names: &mut HashMap<String, f64>, name: &str, by: f64) {
    if let Some(total) = names.get_mut(name) {
        *total += by;
    } else if names.len() < MAX_NAMES && name.chars().count() <= MAX_NAME_CHARS {
        names.insert(name.to_owned(), by);
    }
}

fn top(names: HashMap<String, f64>) -> Vec<NameCount> {
    let mut names: Vec<_> = names
        .into_iter()
        .map(|(name, count)| NameCount { name, count })
        .collect();
    names.sort_by(|a, b| {
        b.count
            .total_cmp(&a.count)
            .then_with(|| a.name.cmp(&b.name))
    });
    names.truncate(TOP);
    names
}

fn describe(mut numbers: Vec<(f64, u32)>) -> Option<NumberSummary> {
    numbers.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (min, max) = (numbers.first()?.0, numbers.last()?.0);
    let at = |share: f64| numbers[((numbers.len() - 1) as f64 * share).round() as usize].0;
    // A few extreme values must not squeeze everyone else into one bucket.
    let high = at(0.99);
    let whole = numbers.iter().all(|(n, _)| n.fract() == 0.0);
    let step = step((high - min) / MAX_BUCKETS, whole);
    let start = (min / step).floor() * step;
    let index = |number: f64| ((number - start) / step).floor().max(0.0);
    // They still get their own buckets when there is room.
    let last = if index(max) <= MAX_BUCKETS {
        index(max)
    } else {
        index(high)
    } as usize;
    let mut buckets: Vec<(i64, HashSet<u32>)> = vec![Default::default(); last + 1];
    for (number, player) in &numbers {
        let bucket = &mut buckets[(index(*number) as usize).min(last)];
        bucket.0 += 1;
        bucket.1.insert(*player);
    }
    Some(NumberSummary {
        min,
        max,
        median: at(0.5),
        mean: numbers.iter().map(|(n, _)| n / numbers.len() as f64).sum(),
        step,
        whole,
        buckets: buckets
            .into_iter()
            .enumerate()
            .map(|(i, (count, players))| Bucket {
                from: start + i as f64 * step,
                count,
                players: players.len() as i64,
            })
            .collect(),
    })
}

/// The next round bucket size: 1, 2 or 5 times a power of ten.
fn step(least: f64, whole: bool) -> f64 {
    if least <= 0.0 || (whole && least <= 1.0) {
        return 1.0;
    }
    let power = 10f64.powf(least.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|n| n * power)
        .find(|step| *step >= least)
        .unwrap_or(least)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn summarize(params: impl IntoIterator<Item = (&'static str, Value)>) -> Vec<ParamSummary> {
        let mut summary = Summary::default();
        for (player, params) in params {
            summary.add(player.to_owned(), &params);
        }
        summary.finish()
    }

    fn names(counts: &[NameCount]) -> Vec<(&str, f64)> {
        counts.iter().map(|c| (c.name.as_str(), c.count)).collect()
    }

    #[test]
    fn each_kind_of_param_gets_its_own_summary() {
        let params = summarize([
            (
                "a",
                json!({"level": 1, "won": true, "picks": {"blade": 2, "boots": 1}, "tags": ["x"]}),
            ),
            (
                "a",
                json!({"level": 3, "won": false, "picks": {"blade": 1, "note": "text"}}),
            ),
            ("b", json!({"level": 3, "won": true, "nothing": null})),
            ("b", json!("not an object")),
        ]);
        let of = |name: &str| params.iter().find(|p| p.name == name).unwrap();
        assert_eq!(params.len(), 4);
        assert_eq!(names(&of("won").values), [("true", 2.0), ("false", 1.0)]);
        assert_eq!(names(&of("picks").totals), [("blade", 3.0), ("boots", 1.0)]);
        let level = of("level").numbers.as_ref().unwrap();
        assert_eq!(
            (level.min, level.max, level.median, level.step),
            (1.0, 3.0, 3.0, 1.0)
        );
        let buckets: Vec<_> = level
            .buckets
            .iter()
            .map(|b| (b.from, b.count, b.players))
            .collect();
        assert_eq!(buckets, [(1.0, 1, 1), (2.0, 0, 0), (3.0, 2, 2)]);
    }

    #[test]
    fn buckets_are_round_and_one_huge_value_does_not_squeeze_them() {
        let mut runs: Vec<_> = (0..200).map(|i| ("p", json!({"seconds": i}))).collect();
        runs.push(("cheater", json!({"seconds": 1e300})));
        let params = summarize(runs);
        let seconds = params[0].numbers.as_ref().unwrap();
        assert_eq!(
            (seconds.step, seconds.buckets.len(), seconds.max),
            (20.0, 10, 1e300)
        );
        assert_eq!(seconds.buckets.iter().map(|b| b.count).sum::<i64>(), 201);
    }

    #[test]
    fn rare_high_values_keep_their_bucket_when_there_is_room() {
        let mut levels: Vec<_> = (0..500)
            .map(|i| ("p", json!({"level": 1 + i % 5})))
            .collect();
        levels.push(("q", json!({"level": 7})));
        let params = summarize(levels);
        let buckets = &params[0].numbers.as_ref().unwrap().buckets;
        let counts: Vec<_> = buckets.iter().map(|b| (b.from, b.count)).collect();
        assert_eq!(counts[4..], [(5.0, 100), (6.0, 0), (7.0, 1)]);
    }

    #[test]
    fn equal_negative_and_small_numbers_work() {
        let one = |values: &[f64]| {
            let events: Vec<_> = values.iter().map(|v| ("p", json!({"x": v}))).collect();
            summarize(events).remove(0).numbers.unwrap()
        };
        assert_eq!(one(&[5.0, 5.0]).buckets.len(), 1);
        assert!(one(&[5.0, 6.0]).whole);
        assert!(!one(&[2.5, 3.0]).whole);
        assert_eq!(one(&[-3.0, 2.0]).buckets.first().unwrap().from, -3.0);
        let small = one(&[0.001, 0.002, 0.010]);
        assert!(small.buckets.len() <= 13 && small.step < 0.01, "{small:?}");
    }

    #[test]
    fn fake_events_cannot_make_it_large() {
        let many: Value = (0..500)
            .map(|i| (format!("p{i}"), json!(1)))
            .collect::<serde_json::Map<_, _>>()
            .into();
        assert_eq!(summarize([("p", many)]).len(), MAX_PARAMS);
        let texts = (0..5000).map(|i| ("p", json!({"t": format!("{i}")})));
        assert_eq!(summarize(texts)[0].values.len(), TOP);
        assert!(summarize([("p", json!({"t": "x".repeat(500)}))]).is_empty());
    }
}
