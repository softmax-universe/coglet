//! What a coglet expects, written down before it can know, and how far off it was.
//!
//! A [`Forecast`] gives a chance to every outcome there can be. Later it is settled with
//! the one that came true. One record and one score serve every coglet that predicts,
//! whether it guesses the answer to a question, the cost of a job or if a change helps.
//!
//! **Surprise** is `-log2` of the chance that the outcome was given, in bits: near 0 for
//! what was certain, 1 for a coin toss, about 7 for one in a hundred. Its mean is a proper
//! score: nobody does better on average than by saying what they believe, but for the
//! little that [`DOUBT`] shifts near certainty. Whoever is vague pays with more surprise than somebody who knows, so vagueness is no way out.
//!
//! **Surprise says where to look and is no reward.** A coglet paid for little surprise
//! learns to do dull things, and one paid for much of it learns to guess badly. And a
//! coin is surprising each time without teaching anything. So compare it with what the
//! forecast itself expected ([`Forecast::expected`]), and with what somebody would
//! have scored who only counts how often each outcome came ([`Tally::skill`]).
//!
//! A number is predicted over [`Buckets`] that are the same for every forecast of its
//! kind. Buckets picked anew for each forecast could be made so wide that nothing misses.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Most outcomes of a forecast.
pub const MAX_OUTCOMES: usize = 64;
/// The share of every forecast that is spread evenly over all outcomes. Nothing is
/// ever impossible, so one miss costs a lot and not everything. So being certain and
/// right costs a hundredth of a bit as well.
pub const DOUBT: f64 = 0.01;

/// Who expects what, about what, and since when.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "Stated")]
pub struct Forecast {
    /// Who says so, with its version: another version is another forecaster.
    pub by: String,
    /// What it is about, by a name that whoever settles it knows too.
    pub about: String,
    /// When it was made, in microseconds. It has to be before the outcome was known.
    pub at: u64,
    /// The chance of each outcome. They add up to 1.
    chances: BTreeMap<String, f64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stated {
    by: String,
    about: String,
    at: u64,
    chances: BTreeMap<String, f64>,
}

impl TryFrom<Stated> for Forecast {
    type Error = String;
    /// Takes chances as they were saved, without adding doubt once more.
    fn try_from(s: Stated) -> Result<Self, String> {
        let sum = total(&s.chances)?;
        if (sum - 1.0).abs() > 1e-6 || s.chances.values().any(|c| *c <= 0.0) {
            return Err("the chances of a forecast are above 0 and add up to 1".into());
        }
        let Stated {
            by,
            about,
            at,
            chances,
        } = s;
        Ok(Self {
            by,
            about,
            at,
            chances,
        })
    }
}

fn total(weights: &BTreeMap<String, f64>) -> Result<f64, String> {
    if !(2..=MAX_OUTCOMES).contains(&weights.len()) {
        return Err(format!("a forecast has 2 to {MAX_OUTCOMES} outcomes"));
    }
    let sum: f64 = weights.values().sum();
    if weights.values().any(|w| !w.is_finite() || *w < 0.0) || !sum.is_finite() || sum <= 0.0 {
        return Err("a chance is a number from 0 up, and one of them is above 0".into());
    }
    Ok(sum)
}

/// A chance with doubt mixed in. `even` is the chance if nothing were known.
fn doubted(chance: f64, even: f64) -> f64 {
    (1.0 - DOUBT) * chance + DOUBT * even
}

impl Forecast {
    /// `weights` has every outcome there can be, also those nobody expects. Where people
    /// answer in their own words, one of them is `other`. They need not add up to 1.
    pub fn new(
        by: impl Into<String>,
        about: impl Into<String>,
        at: u64,
        weights: BTreeMap<String, f64>,
    ) -> Result<Self, String> {
        let sum = total(&weights)?;
        let even = 1.0 / weights.len() as f64;
        let doubted = |w: f64| doubted(w / sum, even);
        let chances = weights.into_iter().map(|(o, w)| (o, doubted(w))).collect();
        Ok(Self {
            by: by.into(),
            about: about.into(),
            at,
            chances,
        })
    }

    pub fn chances(&self) -> &BTreeMap<String, f64> {
        &self.chances
    }

    /// The likeliest outcome and its chance.
    pub fn best(&self) -> (&str, f64) {
        let best = self.chances.iter().max_by(|a, b| a.1.total_cmp(b.1));
        let (outcome, chance) = best.expect("there are at least two");
        (outcome, *chance)
    }

    /// The surprise in bits if this is what happened. Nothing for an outcome the
    /// forecast doesn't have: it can't be scored, and that is a fault of the forecaster.
    pub fn surprise(&self, outcome: &str) -> Option<f64> {
        self.chances.get(outcome).map(|c| -c.log2())
    }

    /// The surprise it expects on average if it is right about the chances. It is large
    /// where the forecaster knows that it doesn't know.
    pub fn expected(&self) -> f64 {
        self.chances.values().map(|c| -c * c.log2()).sum()
    }

    /// How much the surprise varies, if it is right about the chances.
    fn variance(&self) -> f64 {
        let mean = self.expected();
        let square = |c: &f64| c * (-c.log2() - mean).powi(2);
        self.chances.values().map(square).sum()
    }
}

/// How well one forecaster has done on one kind of question. It keeps a count for every
/// outcome that came, so the outcomes are a fixed set and no names made up each time.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tally {
    pub settled: u64,
    /// How often something came that the forecast didn't have. No score shows these, so
    /// look at this number beside them.
    #[serde(default)]
    pub missed: u64,
    /// The surprise of all of them together, what the forecasts expected of it, and how
    /// much that varies.
    bits: f64,
    expected: f64,
    variance: f64,
    /// The surprise of somebody who only counts the outcomes so far.
    counting: f64,
    counts: BTreeMap<String, u64>,
}

impl Tally {
    /// Counts one more and returns its surprise. An outcome that the forecast doesn't
    /// have only counts as missed. Settle each forecast once, in the order the outcomes
    /// came.
    pub fn settle(&mut self, forecast: &Forecast, outcome: &str) -> Option<f64> {
        let Some(bits) = forecast.surprise(outcome) else {
            self.missed += 1;
            return None;
        };
        let seen = |o: &str| self.counts.get(o).copied().unwrap_or(0) as f64 + 0.5;
        let all: f64 = forecast.chances.keys().map(|o| seen(o)).sum();
        // With the same doubt as every forecast, or nobody could keep up with it where
        // the answer is always the same.
        let even = 1.0 / forecast.chances.len() as f64;
        self.counting -= doubted(seen(outcome) / all, even).log2();
        self.settled += 1;
        self.bits += bits;
        self.expected += forecast.expected();
        self.variance += forecast.variance();
        *self.counts.entry(outcome.to_owned()).or_default() += 1;
        Some(bits)
    }

    /// The mean surprise in bits.
    pub fn mean(&self) -> Option<f64> {
        (self.settled > 0).then(|| self.bits / self.settled as f64)
    }

    /// How much of the surprise the forecaster saves against somebody who only counts:
    /// near 1 if it always knew, 0 if counting does as well, below 0 if counting does
    /// better. Where the answer is nearly always the same, counting knows it too, and even
    /// the best forecaster comes out near 0.
    pub fn skill(&self) -> Option<f64> {
        (self.settled > 0 && self.counting > 0.0).then(|| 1.0 - self.bits / self.counting)
    }

    /// How far the surprise is above what the forecasts expected, in standard deviations.
    /// Above 3 the world is not what the forecaster takes it for, and somebody should
    /// look. Far below 0 it knows more than it dares to say, or it was certain and right a
    /// thousand times. It means little for less than some twenty forecasts. A forecast that
    /// gives all outcomes the same chance adds nothing to it, as each surprises the same,
    /// so there is none if all were like that. [`Tally::skill`] shows those.
    pub fn drift(&self) -> Option<f64> {
        let sd = self.variance.sqrt();
        (sd > 1e-9).then(|| (self.bits - self.expected) / sd)
    }
}

/// Fixed outcomes for a number above 0: each bucket ends at twice the end of the one
/// before. The first has all that is less, and the last all that is more. A bucket is named
/// by its number, so start a new [`Tally`] when `first` or `ends` change.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Buckets {
    /// Where the first bucket ends.
    pub first: f64,
    /// How many ends there are. There is one bucket more than that.
    pub ends: u32,
}

impl Buckets {
    fn end(&self, n: u32) -> f64 {
        self.first * f64::from(n).exp2()
    }

    fn usable(&self) -> Result<(), String> {
        let most = MAX_OUTCOMES as u32 - 1;
        if !(self.first.is_finite() && self.first > 0.0 && (1..=most).contains(&self.ends)) {
            return Err(format!("buckets start above 0 and have 1 to {most} ends"));
        }
        Ok(())
    }

    /// Named by its number, with zeros in front so that they sort.
    fn name(n: u32) -> String {
        format!("{n:02}")
    }

    /// The bucket a number is in.
    pub fn of(&self, value: f64) -> Result<String, String> {
        self.usable()?;
        if value.is_nan() {
            return Err("only a number is in a bucket".into());
        }
        let n = (0..self.ends).find(|n| value < self.end(*n));
        Ok(Self::name(n.unwrap_or(self.ends)))
    }

    /// Weights for [`Forecast::new`], of a number whose logarithm (`ln`) is normal with
    /// this mean and standard deviation, as costs and times nearly are.
    pub fn log_normal(&self, mean: f64, sd: f64) -> Result<BTreeMap<String, f64>, String> {
        self.usable()?;
        if !mean.is_finite() || !sd.is_finite() || sd <= 0.0 {
            return Err("the mean is a number and the deviation one above 0".into());
        }
        let below = |n: u32| normal((self.end(n).ln() - mean) / sd);
        let mut weights = BTreeMap::new();
        let mut before = 0.0;
        for n in 0..self.ends {
            let now = below(n);
            weights.insert(Self::name(n), f64::max(now - before, 0.0));
            before = now;
        }
        weights.insert(Self::name(self.ends), f64::max(1.0 - before, 0.0));
        Ok(weights)
    }
}

/// The chance that a standard normal number is below `z`, within 0.0000002
/// (Abramowitz and Stegun, 26.2.17).
fn normal(z: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.231_641_9 * z.abs());
    let terms = [
        0.319_381_530,
        -0.356_563_782,
        1.781_477_937,
        -1.821_255_978,
        1.330_274_429,
    ];
    let sum = terms.iter().rev().fold(0.0, |sum, term| (sum + term) * t);
    let above = (-z * z / 2.0).exp() / std::f64::consts::TAU.sqrt() * sum;
    if z >= 0.0 { 1.0 - above } else { above }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn yes(chance: f64) -> Forecast {
        let weights = [("yes".into(), chance), ("no".into(), 1.0 - chance)];
        Forecast::new("test@1", "q", 1, weights.into()).unwrap()
    }

    /// The mean surprise of `said` if yes comes with the chance `real`.
    fn score(said: f64, real: f64) -> f64 {
        let f = yes(said);
        real * f.surprise("yes").unwrap() + (1.0 - real) * f.surprise("no").unwrap()
    }

    #[test]
    fn what_was_expected_surprises_little() {
        assert!(yes(0.99).surprise("yes").unwrap() < 0.03);
        assert!((yes(0.5).surprise("yes").unwrap() - 1.0).abs() < 1e-9);
        // Being sure and wrong costs a lot, and never everything.
        let worst = yes(1.0).surprise("no").unwrap();
        assert!((7.0..8.0).contains(&worst), "{worst}");
        assert_eq!(yes(0.5).surprise("maybe"), None);
        assert_eq!(yes(0.8).best().0, "yes");
    }

    #[test]
    fn nobody_gains_by_saying_what_they_do_not_believe() {
        for real in [0.1, 0.3, 0.5, 0.8, 0.95] {
            let honest = score(real, real);
            for said in 0..=100 {
                let other = score(f64::from(said) / 100.0, real);
                assert!(honest <= other + 1e-3, "{real} said as {said}%");
            }
        }
    }

    #[test]
    fn a_coin_is_no_news() {
        let mut coin = Tally::default();
        for n in 0..200 {
            let outcome = if n % 2 == 0 { "yes" } else { "no" };
            coin.settle(&yes(0.5), outcome).unwrap();
        }
        assert!((coin.mean().unwrap() - 1.0).abs() < 1e-9);
        // It always surprises and never as more than it said it would.
        assert!(coin.drift().is_none_or(|d| d.abs() < 0.1));
        assert!(coin.skill().unwrap().abs() < 0.05);
    }

    #[test]
    fn a_world_that_changed_shows() {
        let run = |chance: f64, yes_of_10: u32| {
            let mut tally = Tally::default();
            for n in 0..100 {
                let outcome = if n % 10 < yes_of_10 { "yes" } else { "no" };
                tally.settle(&yes(chance), outcome).unwrap();
            }
            tally
        };
        assert!(run(0.9, 9).drift().unwrap().abs() < 1.0);
        assert!(run(0.9, 6).drift().unwrap() > 3.0);
        // It was right every time and said only 60 percent.
        assert!(run(0.6, 10).drift().unwrap() < -3.0);
        // Always saying the usual answer is no skill, though it is mostly right.
        assert!(run(0.9, 9).skill().unwrap() < 0.1);
        assert!(run(0.9, 6).skill().unwrap() < 0.0);
    }

    #[test]
    fn whoever_knows_more_than_the_usual_answer_has_skill() {
        let mut tally = Tally::default();
        assert_eq!(
            (tally.mean(), tally.skill(), tally.drift()),
            (None, None, None)
        );
        for n in 0..100 {
            let is_yes = n % 2 == 0;
            let f = yes(if is_yes { 0.9 } else { 0.1 });
            tally.settle(&f, if is_yes { "yes" } else { "no" }).unwrap();
        }
        assert!(tally.skill().unwrap() > 0.8);
        let before = tally.clone();
        assert_eq!(tally.settle(&yes(0.5), "maybe"), None);
        assert_eq!((tally.settled, tally.missed), (100, 1));
        assert_eq!(
            (tally.mean(), tally.skill()),
            (before.mean(), before.skill())
        );
        let saved = serde_json::to_string(&tally).unwrap();
        assert_eq!(serde_json::from_str::<Tally>(&saved).unwrap(), tally);
    }

    #[test]
    fn being_certain_and_right_is_never_worse_than_counting() {
        let mut tally = Tally::default();
        for _ in 0..20_000 {
            tally.settle(&yes(1.0), "yes").unwrap();
        }
        assert!(tally.skill().unwrap() > 0.0);
    }

    #[test]
    fn a_forecast_is_read_back_as_it_was_made() {
        let f = yes(1.0);
        let saved = serde_json::to_value(&f).unwrap();
        assert_eq!(serde_json::from_value::<Forecast>(saved).unwrap(), f);
        let with = |chances| json!({"by": "a", "about": "b", "at": 1, "chances": chances});
        for bad in [
            json!({}),
            json!({"yes": 1.0}),
            json!({"yes": 0.5, "no": 0.4}),
            json!({"yes": 1.0, "no": 0.0}),
            json!({"yes": 1.5, "no": -0.5}),
        ] {
            assert!(serde_json::from_value::<Forecast>(with(bad)).is_err());
        }
        let new = |w: [f64; 2]| {
            let weights = [("yes".into(), w[0]), ("no".into(), w[1])];
            Forecast::new("a", "b", 1, weights.into())
        };
        for bad in [
            [0.0, 0.0],
            [f64::NAN, 1.0],
            [-1.0, 2.0],
            [f64::INFINITY, 1.0],
        ] {
            assert!(new(bad).is_err());
        }
        assert_eq!(new([3.0, 1.0]).unwrap(), new([0.75, 0.25]).unwrap());
        // Weights as small as numbers get still make chances that can be read back.
        let tiny = new([5e-324, 5e-324]).unwrap();
        let saved = serde_json::to_string(&tiny).unwrap();
        assert_eq!(serde_json::from_str::<Forecast>(&saved).unwrap(), tiny);
    }

    #[test]
    fn a_number_falls_into_one_bucket() {
        let dollars = Buckets {
            first: 0.25,
            ends: 8,
        };
        let of = |v| dollars.of(v).unwrap();
        assert_eq!((of(0.0), of(0.24)), ("00".into(), "00".into()));
        assert_eq!((of(0.25), of(1.0)), ("01".into(), "03".into()));
        assert_eq!((of(32.0), of(1e9)), ("08".into(), "08".into()));
        assert!(dollars.of(f64::NAN).is_err());
        for (first, ends) in [(0.0, 3), (f64::NAN, 3), (1.0, 0), (1.0, 64)] {
            assert!(Buckets { first, ends }.of(1.0).is_err());
        }
    }

    #[test]
    fn a_sharp_guess_beats_a_vague_one_if_it_is_right() {
        let dollars = Buckets {
            first: 0.25,
            ends: 8,
        };
        let guess = |usd: f64, sd| {
            let weights = dollars.log_normal(usd.ln(), sd).unwrap();
            assert!((weights.values().sum::<f64>() - 1.0).abs() < 1e-6);
            Forecast::new("test@1", "job", 1, weights).unwrap()
        };
        let bits = |f: &Forecast, usd| f.surprise(&dollars.of(usd).unwrap()).unwrap();
        let (sharp, vague) = (guess(3.0, 0.3), guess(3.0, 1.5));
        assert!(bits(&sharp, 3.1) < bits(&vague, 3.1));
        assert!(bits(&sharp, 20.0) > bits(&vague, 20.0));
        assert_eq!(sharp.best().0, dollars.of(3.0).unwrap());
        assert!(dollars.log_normal(0.0, 0.0).is_err());
        assert!(dollars.log_normal(f64::NAN, 1.0).is_err());
    }

    #[test]
    fn the_normal_curve_is_right() {
        for (z, p) in [
            (0.0, 0.5),
            (1.0, 0.841_344_7),
            (-1.96, 0.024_997_9),
            (9.0, 1.0),
        ] {
            assert!((normal(z) - p).abs() < 3e-7, "{z}");
        }
    }
}
