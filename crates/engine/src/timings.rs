//! How long generations take, learned from the ones that were made (user request, 2026-12-13: the
//! progress of Generative Fill, and most of all New Lighting, was far off).
//!
//! A generating command says which steps its job goes through ([`Plan`]: each request to Google,
//! each local model, the work around them), with what each one works on: its size, how many
//! requests, the prompt's length. Every step that ends is kept with the time it took
//! ([`Entry`], in the preferences' `generationTimes`), and the next job's steps are expected to
//! take what the alike ones took ([`expect`]): the same kind of step first, the ones most like it
//! in size and prompt and the latest counting most. The job's progress is then the share of its
//! time that has passed, all steps together, and it can say how long is left.
//!
//! Answers vary (14 to 53 s for the same size), so a step's time is a spread, not a number:
//! once a step runs past what it usually takes, what is left is worked out from how long such
//! late ones go on ([`Expect::left`]), and the bar slows down instead of standing at the end.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Session;

/// Entries kept of one kind of step, and in all.
const KEPT_OF_A_KIND: usize = 24;
const KEPT: usize = 240;
/// What a step further back counts for, for each newer one of its kind.
const AGE: f64 = 0.92;
/// How much the built-in time counts beside the measured ones (each at most 1).
const BUILT_IN: f64 = 0.5;
/// The spread (of the logarithm) before anything is measured, how much it counts, and the least.
const SPREAD: f64 = 0.35;
const SPREAD_WEIGHT: f64 = 1.0;
const LEAST_SPREAD: f64 = 0.12;
/// Google's answers whose kind hasn't been measured yet take the others' times at this weight.
const OTHER_KIND: f64 = 0.15;

/// One step of a job, and what it works on.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// What it does (`"fill"`, `"map.normals"`, …).
    pub what: &'static str,
    /// What does it: the model, `"… (loading)"` while it isn't loaded, or `""` for work of ours.
    pub model: String,
    /// The size of what it works on (as sent, for a request).
    pub size: (u32, u32),
    /// How many times it is done (requests one after the other).
    pub count: u32,
    /// The prompt's length, characters.
    pub prompt: u32,
}

/// The longest side sent to Google.
const SENT: u32 = photocraft_ml::gemini::MAX_SEND;

impl Step {
    /// Work done on this computer over `size`, by `model` (`""`: no model).
    pub fn local(what: &'static str, model: impl Into<String>, size: (u32, u32)) -> Self {
        Self { what, model: model.into(), size, count: 1, prompt: 0 }
    }

    /// A request to Google for a picture of `size`, scaled down as it is sent.
    pub fn request(what: &'static str, model: impl Into<String>, size: (u32, u32), prompt: &str) -> Self {
        let long = size.0.max(size.1).max(1);
        let sent = |v: u32| if long > SENT { (u64::from(v) * u64::from(SENT) / u64::from(long)) as u32 } else { v };
        Self { what, model: model.into(), size: (sent(size.0), sent(size.1)), count: 1, prompt: u32::try_from(prompt.chars().count()).unwrap_or(u32::MAX) }
    }

    pub fn times(mut self, count: usize) -> Self {
        self.count = u32::try_from(count).unwrap_or(u32::MAX).max(1);
        self
    }

    fn megapixels(&self) -> f64 {
        megapixels(self.size.0, self.size.1)
    }

    /// A step of ours takes as long as its area: its times are compared a megapixel.
    fn by_area(&self) -> bool {
        by_area(&self.model)
    }
}

fn by_area(model: &str) -> bool {
    model.is_empty()
}

fn megapixels(w: u32, h: u32) -> f64 {
    (f64::from(w) * f64::from(h) / 1e6).max(0.01)
}

/// A step that was done: what it was, and how long one of its `count` took.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Entry {
    pub what: String,
    pub model: String,
    pub width: u32,
    pub height: u32,
    pub count: u32,
    pub prompt: u32,
    /// Seconds, for each one of `count`.
    pub seconds: f64,
    /// When it ended (seconds since 1970, UTC; 0: unknown).
    pub at: u64,
}

impl Entry {
    fn of(step: &Step, seconds: f64) -> Self {
        let at = web_time::SystemTime::now().duration_since(web_time::SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        Self {
            what: step.what.into(),
            model: step.model.clone(),
            width: step.size.0,
            height: step.size.1,
            count: step.count,
            prompt: step.prompt,
            seconds: seconds / f64::from(step.count.max(1)),
            at,
        }
    }

    fn usable(&self) -> bool {
        self.seconds.is_finite() && self.seconds > 0.0 && self.seconds < 3600.0
    }
}

/// What a step is expected to take: a log-normal spread of seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Expect {
    mu: f64,
    sigma: f64,
}

impl Expect {
    fn new(seconds: f64, sigma: f64) -> Self {
        Self { mu: seconds.max(0.01).ln(), sigma: sigma.max(LEAST_SPREAD) }
    }

    /// The mean.
    pub fn seconds(&self) -> f64 {
        (self.mu + self.sigma * self.sigma / 2.0).exp()
    }

    /// The seconds left, on average, of one that has run `t` seconds and isn't done.
    pub fn left(&self, t: f64) -> f64 {
        if t.is_nan() || t <= 0.0 {
            return self.seconds();
        }
        let z = (t.ln() - self.mu) / self.sigma;
        // Far past any usual time the tail's own formula: the ratio below would be 0 / 0.
        if z > 3.0 {
            return t * self.sigma / z;
        }
        (self.seconds() * upper(z - self.sigma) / upper(z) - t).max(0.0)
    }
}

/// The share of a standard normal spread above `z` (Abramowitz and Stegun 26.2.17).
fn upper(z: f64) -> f64 {
    if z < 0.0 {
        return 1.0 - upper(-z);
    }
    let k = 1.0 / (1.0 + 0.231_641_9 * z);
    let poly = k * (0.319_381_530 + k * (-0.356_563_782 + k * (1.781_477_937 + k * (-1.821_255_978 + k * 1.330_274_429))));
    (-z * z / 2.0).exp() / (2.0 * std::f64::consts::PI).sqrt() * poly
}

/// The time of a step of this kind before any was measured here, seconds (a megapixel for work of
/// ours): what the user's own generations took up to 2026-12-13.
fn built_in(step: &Step) -> f64 {
    let loading = step.model.ends_with(LOADING);
    match step.what {
        "map.depth" => 14.0,
        "map.normals" | "map.occlusion" => 27.0,
        "split.layers" => 172.0,
        "depth" => {
            if loading {
                5.0
            } else {
                0.6
            }
        }
        _ if is_google(&step.model) => 30.0,
        _ if loading => 15.0,
        _ if step.by_area() => 0.4,
        _ => 2.0,
    }
}

/// What a model's name ends with while it has to be loaded first.
const LOADING: &str = " (loading)";

/// `name`, or `name` while it has to be loaded first: that takes seconds more, once a run.
pub fn model_name(name: &str, ready: bool) -> String {
    if ready { name.to_string() } else { format!("{name}{LOADING}") }
}

fn is_google(model: &str) -> bool {
    model.starts_with("Nano Banana")
}

/// What `step` is expected to take, from the `past` steps (oldest first).
pub fn expect(past: &[Entry], step: &Step) -> Expect {
    let by_area = step.by_area();
    let unit = |mp: f64| if by_area { mp } else { 1.0 };
    // How alike two sizes (and prompts) are: 1 for the same, half for twice as large (less for
    // work of ours, whose times are already a megapixel's).
    let alike = |e: &Entry| {
        let size = (step.megapixels() / megapixels(e.width, e.height)).ln().abs();
        let words = ((f64::from(step.prompt) + 40.0) / (f64::from(e.prompt) + 40.0)).ln().abs();
        (-size * if by_area { 0.2 } else { 1.0 } - 0.4 * words).exp()
    };
    let same_kind = |e: &&Entry| e.usable() && e.what == step.what && e.model == step.model;
    let other_kind = |e: &&Entry| e.usable() && is_google(&step.model) && e.model == step.model && e.what != "split.layers" && step.what != "split.layers";
    let mut known: Vec<(f64, f64)> = Vec::new();
    for (age, e) in past.iter().rev().filter(same_kind).take(KEPT_OF_A_KIND).enumerate() {
        known.push((alike(e) * AGE.powi(i32::try_from(age).unwrap_or(i32::MAX)), (e.seconds / unit(megapixels(e.width, e.height))).ln()));
    }
    if known.is_empty() {
        for e in past.iter().rev().filter(other_kind).take(KEPT_OF_A_KIND) {
            known.push((OTHER_KIND * alike(e), e.seconds.ln()));
        }
    }
    let first = built_in(step).ln();
    let total = known.iter().map(|k| k.0).sum::<f64>() + BUILT_IN;
    let mu = (known.iter().map(|k| k.0 * k.1).sum::<f64>() + BUILT_IN * first) / total;
    let off = known.iter().map(|k| k.0 * (k.1 - mu).powi(2)).sum::<f64>() + SPREAD_WEIGHT * SPREAD * SPREAD;
    let sigma = (off / (total - BUILT_IN + SPREAD_WEIGHT)).sqrt();
    let each = Expect::new(mu.exp() * unit(step.megapixels()), sigma);
    // Several, one after the other: as many times as long, and evening each other out.
    let n = f64::from(step.count.max(1));
    Expect::new(each.seconds() * n / (each.sigma * each.sigma / n / 2.0).exp(), each.sigma / n.sqrt())
}

/// The times kept so far, for a job to make its [`Plan`] from.
#[derive(Clone, Debug, Default)]
pub struct Times(Vec<Entry>);

impl Times {
    pub fn of(s: &Session) -> Self {
        Self(entries(&s.prefs().generation_times))
    }

    /// `steps`, expected to take what alike ones took.
    pub fn plan(&self, steps: Vec<Step>) -> Plan {
        Plan(
            steps
                .into_iter()
                .map(|step| {
                    let e = expect(&self.0, &step);
                    (step, e)
                })
                .collect(),
        )
    }
}

/// A job's steps in order, each with what it is expected to take.
#[derive(Clone, Debug, Default)]
pub struct Plan(Vec<(Step, Expect)>);

/// A job going through its [`Plan`].
#[derive(Debug)]
pub(crate) struct Run {
    plan: Plan,
    /// The steps before this one are done (or were left out).
    at: usize,
    /// When the step at `at` began (seconds since the job did), if it has.
    began: Option<f64>,
    /// Whether the step under way counts once it ends.
    counts: bool,
    done: Vec<Entry>,
}

impl Run {
    pub(crate) fn new(plan: Plan) -> Self {
        Self { plan, at: 0, began: None, counts: true, done: Vec::new() }
    }

    /// The step under way ended at `now`.
    pub(crate) fn end(&mut self, now: f64) {
        if let Some(began) = self.began.take() {
            if let Some((step, _)) = self.plan.0.get(self.at).filter(|_| self.counts) {
                let e = Entry::of(step, (now - began).max(0.001));
                if e.usable() {
                    self.done.push(e);
                }
            }
            self.at += 1;
        }
        self.counts = true;
    }

    /// Step `what` begins at `now`; the one before it ended, and any between them aren't done.
    pub(crate) fn begin(&mut self, what: &str, now: f64) {
        if self.began.is_some() && self.plan.0.get(self.at).is_some_and(|(s, _)| s.what == what) {
            return;
        }
        self.end(now);
        if let Some(i) = self.plan.0.iter().skip(self.at).position(|(s, _)| s.what == what) {
            self.at += i;
            self.began = Some(now);
        }
    }

    /// The step under way failed (the job goes on without it): how long it took says nothing.
    pub(crate) fn failed(&mut self) {
        self.counts = false;
    }

    /// Seconds left at `now`.
    pub(crate) fn left(&self, now: f64) -> f64 {
        let mut steps = self.plan.0.iter().skip(self.at).map(|(_, e)| e);
        let under_way = match self.began {
            Some(b) => steps.next().map_or(0.0, |e| e.left(now - b)),
            None => 0.0,
        };
        under_way + steps.map(Expect::seconds).sum::<f64>()
    }

    /// The share of the job's time that has passed at `now`.
    pub(crate) fn fraction(&self, now: f64) -> f32 {
        let left = self.left(now);
        if now + left > 0.0 { (now / (now + left)) as f32 } else { 0.0 }
    }

    pub(crate) fn take_done(&mut self) -> Vec<Entry> {
        std::mem::take(&mut self.done)
    }
}

/// The entries kept in the preferences (`generationTimes`); ones that don't read are left out.
pub fn entries(kept: &Value) -> Vec<Entry> {
    kept.as_array().map(|a| a.iter().filter_map(|v| serde_json::from_value(v.clone()).ok()).collect()).unwrap_or_default()
}

/// `kept` with `new` after it, the oldest of a kind left out when there are too many.
fn with(kept: &Value, new: Vec<Entry>) -> Value {
    let mut all = entries(kept);
    all.extend(new);
    let mut counts: std::collections::HashMap<(String, String), usize> = std::collections::HashMap::new();
    let mut out: Vec<Entry> = Vec::with_capacity(all.len());
    for e in all.into_iter().rev() {
        let n = counts.entry((e.what.clone(), e.model.clone())).or_default();
        *n += 1;
        if *n <= KEPT_OF_A_KIND && out.len() < KEPT {
            out.push(e);
        }
    }
    out.reverse();
    serde_json::to_value(out).unwrap_or(Value::Null)
}

impl Session {
    /// Keep how long these steps took, for later jobs to go by.
    pub(crate) fn keep_times(&mut self, done: Vec<Entry>) {
        if done.is_empty() {
            return;
        }
        let kept = with(&self.prefs().generation_times, done);
        self.prefs.edit(|p| p.generation_times = kept);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(what: &str, model: &str, size: (u32, u32), seconds: f64) -> Entry {
        Entry { what: what.into(), model: model.into(), width: size.0, height: size.1, count: 1, prompt: 0, seconds, at: 0 }
    }

    const NB: &str = "Nano Banana 3";
    const PAGE: (u32, u32) = (1366, 2048);

    #[test]
    fn a_step_is_expected_to_take_what_alike_ones_took() {
        let step = Step::request("map.normals", NB, PAGE, "");
        let first = expect(&[], &step).seconds();
        assert!((20.0..40.0).contains(&first), "{first}");
        let past: Vec<Entry> = (0..6).map(|i| entry("map.normals", NB, PAGE, 60.0 + f64::from(i))).collect();
        let learned = expect(&past, &step).seconds();
        assert!((52.0..68.0).contains(&learned), "{learned}");
        // Ones of another size count for less than ones of its own.
        let mut mixed: Vec<Entry> = (0..4).map(|_| entry("fill", NB, (512, 512), 10.0)).collect();
        mixed.extend((0..4).map(|_| entry("fill", NB, (2048, 2048), 60.0)));
        let small = expect(&mixed, &Step::request("fill", NB, (512, 512), "")).seconds();
        let large = expect(&mixed, &Step::request("fill", NB, (2048, 2048), "")).seconds();
        assert!(small < 20.0 && large > 45.0, "{small} {large}");
        // Another model's times, and unusable ones, aren't taken.
        let other = [entry("map.normals", "Nano Banana 2.1", PAGE, 500.0), entry("map.normals", NB, PAGE, f64::NAN), entry("map.normals", NB, PAGE, -3.0)];
        assert_eq!(expect(&other, &step).seconds(), first);
    }

    #[test]
    fn the_latest_times_count_most_and_a_new_kind_leans_on_the_others() {
        let step = Step::request("map.depth", NB, PAGE, "");
        let past: Vec<Entry> = (0..20).map(|i| entry("map.depth", NB, PAGE, if i < 10 { 12.0 } else { 40.0 })).collect();
        assert!(expect(&past, &step).seconds() > 28.0);
        let new = Step::request("flats", NB, PAGE, "");
        let slow: Vec<Entry> = (0..10).map(|_| entry("map.normals", NB, PAGE, 90.0)).collect();
        assert!(expect(&slow, &new).seconds() > expect(&[], &new).seconds() * 1.5);
    }

    #[test]
    fn work_of_ours_goes_by_its_area_and_requests_by_their_number() {
        let past = [entry("finish", "", (1000, 1000), 1.0), entry("finish", "", (1000, 1000), 1.0)];
        let one = expect(&past, &Step::local("finish", "", (1000, 1000))).seconds();
        let eight = expect(&past, &Step::local("finish", "", (2000, 4000))).seconds();
        assert!(eight > one * 7.0, "{one} {eight}");
        let a = expect(&[], &Step::request("fill", NB, PAGE, "")).seconds();
        let three = expect(&[], &Step::request("fill", NB, PAGE, "").times(3)).seconds();
        assert!((three / a - 3.0).abs() < 0.2, "{a} {three}");
        assert_eq!(Step::request("fill", NB, (4096, 2048), "").size, (2048, 1024), "as it is sent");
    }

    #[test]
    fn what_is_left_shrinks_then_holds_when_a_step_runs_late() {
        let e = Expect::new(27.0, 0.2);
        assert!((e.left(0.0) - e.seconds()).abs() < 1e-9);
        assert!((e.left(10.0) - (e.seconds() - 10.0)).abs() < 0.5);
        let mut t = 0.0;
        while t < 400.0 {
            let left = e.left(t);
            assert!(left.is_finite() && left > 0.0, "{t}: {left}");
            t += 0.25;
        }
        assert!(e.left(40.0) > 1.5 && e.left(40.0) < 12.0, "{}", e.left(40.0));
        // No jump where the tail's formula takes over.
        let at = (e.mu + 3.0 * e.sigma).exp();
        assert!((e.left(at - 0.01) - e.left(at + 0.01)).abs() < 1.0, "{} {}", e.left(at - 0.01), e.left(at + 0.01));
    }

    fn plan(steps: &[(&'static str, f64)]) -> Plan {
        Plan(steps.iter().map(|(w, s)| (Step::request(w, NB, PAGE, ""), Expect::new(*s, 0.15))).collect())
    }

    #[test]
    fn progress_is_the_share_of_the_time_over_all_steps() {
        // New Lighting with all three maps: the last one, a third of the time, was 8 % of the bar.
        let mut r = Run::new(plan(&[("map.depth", 14.0), ("map.normals", 27.0), ("map.occlusion", 27.0)]));
        r.begin("map.depth", 0.0);
        assert_eq!(r.fraction(0.0), 0.0);
        let mut last = 0.0;
        for (what, from, to) in [("map.depth", 0, 14), ("map.normals", 14, 41), ("map.occlusion", 41, 68)] {
            r.begin(what, f64::from(from));
            for t in from..to {
                let f = f64::from(r.fraction(f64::from(t)));
                assert!((f - f64::from(t) / 68.0).abs() < 0.07, "{t}: {f}");
                assert!(f >= last - 0.02);
                last = f;
            }
        }
        r.end(68.0);
        assert_eq!(r.left(68.0), 0.0);
        let done = r.take_done();
        assert_eq!(done.iter().map(|e| e.seconds.round()).collect::<Vec<_>>(), [14.0, 27.0, 27.0]);
        assert!(done.iter().all(|e| e.at > 0));
    }

    #[test]
    fn steps_left_out_or_failed_are_not_kept() {
        let mut r = Run::new(plan(&[("prepare", 1.0), ("look", 20.0), ("finish", 1.0)]));
        r.begin("prepare", 0.0);
        r.begin("finish", 1.0);
        assert!(r.left(1.0) < 2.0, "the one left out isn't waited for");
        r.begin("unknown", 2.0);
        r.end(3.0);
        assert_eq!(r.take_done().iter().map(|e| e.what.clone()).collect::<Vec<_>>(), ["prepare", "finish"]);
        let mut r = Run::new(plan(&[("look", 20.0), ("finish", 1.0)]));
        r.begin("look", 0.0);
        r.failed();
        r.begin("finish", 2.0);
        r.end(3.0);
        assert_eq!(r.take_done().iter().map(|e| e.what.clone()).collect::<Vec<_>>(), ["finish"]);
    }

    #[test]
    fn a_job_tells_how_long_is_left_and_the_next_one_learns_from_it() {
        use crate::jobs::{JobCtx, Started};
        fn job(s: &mut Session, work: impl FnOnce(&JobCtx) -> crate::Result<()> + Send + 'static) -> crate::jobs::JobId {
            let plan = Times::of(s).plan(vec![Step::request("fill", NB, PAGE, "a hat"), Step::local("fill.finish", "", PAGE)]);
            let started = s.start_job("test.generate", Value::Null, "Generate", false, move |ctx| {
                ctx.plan(plan);
                work(ctx)
            }, |_, ()| Ok(Value::Null));
            let Started::Job(id) = started.unwrap() else { panic!("it runs in the background") };
            id
        }
        let wait = std::time::Duration::from_millis(80);
        let mut s = Session::new();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let (began, has_begun) = std::sync::mpsc::channel::<()>();
        let id = job(&mut s, move |ctx| {
            ctx.timed("fill", "Waiting", |_| {
                began.send(()).unwrap();
                std::thread::sleep(wait);
                rx.recv().map_err(|_| crate::EngineError::Cancelled)
            })?;
            ctx.begin("fill.finish", "Finishing");
            // What the work reports itself doesn't count when its steps are timed.
            ctx.progress(0.99, "");
            assert!(ctx.fraction() < 0.5, "{}", ctx.fraction());
            Ok(())
        });
        has_begun.recv().unwrap();
        let info = s.job(id).unwrap();
        assert!(info.left_ms.unwrap() > 20_000.0 && info.progress < 0.05 && info.message == "Waiting", "{info:?}");
        tx.send(()).unwrap();
        s.wait_job(id).unwrap();
        let kept = entries(&s.prefs().generation_times);
        assert_eq!(kept.iter().map(|e| e.what.as_str()).collect::<Vec<_>>(), ["fill", "fill.finish"]);
        assert!((0.08..20.0).contains(&kept[0].seconds) && kept[0].prompt == 5 && (kept[0].width, kept[0].height) == PAGE, "{:?}", kept[0]);
        let step = Step::request("fill", NB, PAGE, "a hat");
        assert!(Times::of(&s).plan(vec![step]).0[0].1.seconds() < 20.0, "it is expected to be quicker now");
        // One that failed says nothing about how long it takes.
        let id = job(&mut s, |ctx| ctx.timed("fill", "", |_| Err(crate::EngineError::Other("refused".into()))));
        assert!(s.wait_job(id).is_err());
        assert_eq!(entries(&s.prefs().generation_times).len(), 2);
    }

    #[test]
    fn the_times_are_kept_between_runs_up_to_a_number() {
        let mut s = Session::new();
        s.keep_times((0..100).map(|i| entry("fill", NB, PAGE, 1.0 + f64::from(i))).collect());
        s.keep_times(vec![entry("flats", NB, PAGE, 5.0)]);
        let kept = entries(&s.prefs().generation_times);
        assert_eq!(kept.len(), KEPT_OF_A_KIND + 1);
        assert_eq!(kept[0].seconds, 77.0, "the oldest go first");
        // Anything else in the file is left out, not an error.
        assert!(entries(&serde_json::json!({"a": 1})).is_empty());
        assert_eq!(entries(&serde_json::json!([3, {"what": "fill", "seconds": 2.0}])).len(), 1);
    }
}
