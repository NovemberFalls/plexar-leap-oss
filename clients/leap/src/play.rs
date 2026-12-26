//! `play`: games of reflexes and memory. The planner says once which game it is and where; from there
//! Leap watches that area itself, many times a second, and clicks. No model is asked while it plays.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use leap_core::Client;
use leap_core::backend::Pixels;
use leap_core::safety::Decision;
use leap_core::transport::Transport;

/// Longest side of the picture that is compared.
const CELLS: u32 = 640;
/// So many cells may differ in two pictures of the same thing.
const NOISE: usize = 60;
const LONGEST_MS: u64 = 600_000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    /// Click as soon as the area changes color.
    React,
    /// Click every target that appears.
    Aim,
    /// Watch what lights up, then click it in the same order.
    Repeat,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    pub kind: Kind,
    pub times: u32,
    /// Where to start, in pixels of the frame `seq`.
    pub at: (f64, f64),
    /// The game runs already: `at` is only a point in it, and is not clicked.
    pub running: bool,
    pub seq: u32,
}

/// What the client loop must do.
pub enum Order {
    /// Find the area of the game in the frame of this size.
    Find(Job, [f64; 2]),
    /// Play in it: left, top, right, bottom in pixels of the frame.
    Play(Job, [f64; 4]),
}

pub enum Reply {
    Area([f64; 4]),
    Over(String),
}

/// `play KIND TIMES X Y [running]`, with coordinates of a picture of size `from`; the frame is `to`.
/// None when it is another line.
pub fn parse(line: &str, from: [f64; 2], to: [f64; 2], seq: u32) -> Option<Result<Job, String>> {
    let rest = line.strip_prefix("play ")?;
    let usage = "play needs a kind, a count and the place to start: play react|aim|repeat TIMES X Y";
    Some(job(rest, from, to, seq).ok_or_else(|| usage.into()))
}

fn job(rest: &str, from: [f64; 2], to: [f64; 2], seq: u32) -> Option<Job> {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let (&[kind, times, x, y], more) = words.split_first_chunk::<4>()?;
    let kind = match kind {
        "react" => Kind::React,
        "aim" => Kind::Aim,
        "repeat" => Kind::Repeat,
        _ => return None,
    };
    let running = match more {
        [] => false,
        ["running"] => true,
        _ => return None,
    };
    let times = times.parse().ok().filter(|n| (1..=200).contains(n))?;
    let on = |v: &str, from: f64, to: f64| {
        let v: f64 = v.parse().ok()?;
        (0.0..=from).contains(&v).then_some(v * to / from)
    };
    Some(Job {
        kind,
        times,
        at: (on(x, from[0], to[0])?, on(y, from[1], to[1])?),
        running,
        seq,
    })
}

type Color = [u8; 3];

fn differ(a: Color, b: Color) -> bool {
    a.iter().zip(b).map(|(a, b)| u32::from(a.abs_diff(b))).sum::<u32>() > 40
}

/// The area, made small.
#[derive(Clone)]
pub struct Small {
    w: usize,
    h: usize,
    px: Vec<Color>,
}

impl Small {
    pub fn new(p: &Pixels) -> Small {
        let step = p.width.max(p.height).div_ceil(CELLS).max(1) as usize;
        let (w, h) = (p.width as usize / step, p.height as usize / step);
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * step + step / 2) * p.width as usize + x * step + step / 2) * p.depth;
                px.push([p.data[i], p.data[i + 1], p.data[i + 2]]);
            }
        }
        Small { w, h, px }
    }

    /// The panel around a point: the connected part in the color most common there. Edges as parts of the picture.
    fn panel(&self, x: f64, y: f64) -> Option<[f64; 4]> {
        let (cx, cy) = ((x * self.w as f64) as usize, (y * self.h as f64) as usize);
        let reach = self.w.min(self.h) / 8;
        let near = |c: usize, of: usize| c.saturating_sub(reach)..(c + reach).min(of);
        let around = || near(cy, self.h).flat_map(|y| near(cx, self.w).map(move |x| y * self.w + x));
        let part = Small {
            w: 1,
            h: 1,
            px: around().map(|i| self.px[i]).collect(),
        };
        let color = part.most()?.0;
        let same: Vec<bool> = self.px.iter().map(|c| !differ(*c, color)).collect();
        let inside = |b: &Blob| {
            around().any(|i| b.x0 <= i % self.w && i % self.w <= b.x1 && b.y0 <= i / self.w && i / self.w <= b.y1)
        };
        let b = blobs(same, self.w).into_iter().filter(inside).max_by_key(|b| b.cells)?;
        let (w, h) = (self.w as f64, self.h as f64);
        let wide = b.x1 - b.x0 >= self.w / 20 && b.y1 - b.y0 >= self.h / 20;
        wide.then_some([
            b.x0 as f64 / w,
            b.y0 as f64 / h,
            (b.x1 + 1) as f64 / w,
            (b.y1 + 1) as f64 / h,
        ])
    }

    /// The color most of it has. None when no color has more than half: something else covers the game.
    fn color(&self) -> Option<Color> {
        self.most().filter(|(_, n)| n * 2 > self.px.len()).map(|(c, _)| c)
    }

    /// The most common color, and in how many cells it is.
    fn most(&self) -> Option<(Color, usize)> {
        let mut seen = vec![0usize; 1 << 15];
        for c in &self.px {
            seen[c.iter().fold(0, |n, v| n << 5 | usize::from(v >> 3))] += 1;
        }
        let (c, n) = seen.into_iter().enumerate().max_by_key(|&(_, n)| n)?;
        Some(([c >> 10, c >> 5, c].map(|v| ((v & 31) << 3) as u8 + 4), n))
    }

    fn unlike(&self, other: &Small) -> Vec<bool> {
        self.px.iter().zip(&other.px).map(|(a, b)| differ(*a, *b)).collect()
    }

    /// The color at a part of the area.
    fn at(&self, x: f64, y: f64) -> Color {
        let cell = |part: f64, of: usize| ((part * of as f64) as usize).min(of - 1);
        self.px[cell(y, self.h) * self.w + cell(x, self.w)]
    }

    /// How much the middle of a shape differs.
    fn unlike_at(&self, other: &Small, b: &Blob) -> u32 {
        let i = (b.y0 + b.y1) / 2 * self.w + (b.x0 + b.x1) / 2;
        let both = self.px[i].iter().zip(other.px[i]);
        both.map(|(a, b)| u32::from(a.abs_diff(b))).sum()
    }

    fn same(&self, other: &Small) -> bool {
        let unlike = self.px.iter().zip(&other.px).filter(|(a, b)| differ(**a, **b));
        (self.w, self.h) == (other.w, other.h) && unlike.count() <= NOISE
    }

    /// The middle of a shape, as parts of the area.
    fn middle(&self, b: &Blob) -> (f64, f64) {
        let mid = |a: usize, b: usize, of: usize| (a + b + 1) as f64 / 2.0 / of as f64;
        (mid(b.x0, b.x1, self.w), mid(b.y0, b.y1, self.h))
    }
}

#[derive(Debug, Clone, Copy)]
struct Blob {
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    cells: usize,
}

impl Blob {
    fn size(&self) -> usize {
        (self.x1 - self.x0 + 1) * (self.y1 - self.y0 + 1)
    }

    /// Not much wider than high and mostly filled: a tile or a target, not a line of text.
    fn compact(&self, most: f64) -> bool {
        let (w, h) = ((self.x1 - self.x0 + 1) as f64, (self.y1 - self.y0 + 1) as f64);
        w / h <= most && h / w <= most && self.cells as f64 >= 0.5 * w * h
    }

    /// The middles are at most half a shape apart.
    fn near(&self, o: &Blob) -> bool {
        (self.x0 + self.x1).abs_diff(o.x0 + o.x1) <= o.x1 - o.x0 + 1
            && (self.y0 + self.y1).abs_diff(o.y0 + o.y1) <= o.y1 - o.y0 + 1
    }

    fn holds(&self, f: &Small, x: f64, y: f64) -> bool {
        let (x, y) = ((x * f.w as f64) as usize, (y * f.h as f64) as usize);
        (self.x0..=self.x1).contains(&x) && (self.y0..=self.y1).contains(&y)
    }

    fn touches(&self, o: &Blob) -> bool {
        self.x0 <= o.x1 && o.x0 <= self.x1 && self.y0 <= o.y1 && o.y0 <= self.y1
    }

    /// How many cells are on inside its edges.
    fn cells_in(&self, on: &[bool], w: usize) -> usize {
        let rows = (self.y0..=self.y1).map(|y| &on[y * w + self.x0..=y * w + self.x1]);
        rows.flatten().filter(|on| **on).count()
    }

    /// The same shape in the same place.
    fn is(&self, o: &Blob) -> bool {
        let edges = [(self.x0, o.x0), (self.y0, o.y0), (self.x1, o.x1), (self.y1, o.y1)];
        edges.iter().all(|(a, b)| a.abs_diff(*b) <= 1)
    }
}

/// The connected shapes in `on`, from the top.
fn blobs(mut on: Vec<bool>, w: usize) -> Vec<Blob> {
    let mut out = Vec::new();
    let mut open = Vec::new();
    for i in 0..on.len() {
        if !std::mem::take(&mut on[i]) {
            continue;
        }
        let mut b = Blob {
            x0: i % w,
            y0: i / w,
            x1: i % w,
            y1: i / w,
            cells: 0,
        };
        open.push(i);
        while let Some(i) = open.pop() {
            let (x, y) = (i % w, i / w);
            b.cells += 1;
            (b.x0, b.x1, b.y1) = (b.x0.min(x), b.x1.max(x), b.y1.max(y));
            let near = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then_some(i + 1),
                i.checked_sub(w),
                Some(i + w),
            ];
            for n in near.into_iter().flatten() {
                if on.get_mut(n).is_some_and(std::mem::take) {
                    open.push(n);
                }
            }
        }
        out.push(b);
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Look,
    /// Parts of the area, from its top left.
    Click(f64, f64),
    End(String),
}

/// Plays one game: it gets every picture and says what to do. Times are in milliseconds.
pub struct Player {
    times: u32,
    done: u32,
    /// Since when there was nothing to click.
    idle: u64,
    game: Game,
}

enum Game {
    React(React),
    Aim(Aim),
    Repeat(Box<Repeat>),
}

impl Player {
    /// `before`: the area before the start button was clicked.
    pub fn new(kind: Kind, times: u32, before: &Small, started: bool) -> Player {
        let game = match kind {
            Kind::React => Game::React(React {
                last: before.color().unwrap_or_default(),
                since: None,
                next: if started { Next::Ready } else { Next::Go },
            }),
            Kind::Aim => Game::Aim(Aim {
                before: if started { shapes(before) } else { Vec::new() },
                seen: None,
                hit: None,
                tries: 0,
            }),
            Kind::Repeat => Game::Repeat(Box::default()),
        };
        Player {
            times,
            done: 0,
            idle: 0,
            game,
        }
    }

    pub fn see(&mut self, now: u64, f: &Small) -> Step {
        if now > LONGEST_MS {
            return self.end("the time is up");
        }
        if self.done >= self.times {
            return self.end("all of them");
        }
        let ((step, scored), patience) = match &mut self.game {
            Game::React(g) => (g.see(now, f), 20_000),
            Game::Aim(g) => (g.see(now, f), 3_000),
            Game::Repeat(g) => (g.see(now, f), 8_000),
        };
        // A long show is not idle.
        if let Game::Repeat(g) = &self.game {
            self.idle = self.idle.max(g.seen.last().map_or(0, |(at, _)| *at));
        }
        self.done += u32::from(scored);
        if step != Step::Look {
            self.idle = now;
        } else if now > self.idle + patience {
            return self.end("then nothing more happened, or something covers the game");
        }
        step
    }

    fn end(&self, why: &str) -> Step {
        let what = match self.game {
            Game::React(_) => "reactions",
            Game::Aim(_) => "targets",
            Game::Repeat(_) => "rounds",
        };
        Step::End(format!("{} {what}, {why}", self.done))
    }
}

/// What the next change of color means.
#[derive(Clone, Copy)]
enum Next {
    /// The color to wait on.
    Ready,
    /// The signal: click at once.
    Go,
    /// The result, which a click takes away.
    Result,
}

struct React {
    last: Color,
    /// When the new color came.
    since: Option<u64>,
    next: Next,
}

impl React {
    fn see(&mut self, now: u64, f: &Small) -> (Step, bool) {
        let Some(c) = f.color() else {
            return (Step::Look, false);
        };
        if !differ(c, self.last) {
            self.since = None;
            return (Step::Look, false);
        }
        let steady = match self.next {
            Next::Ready => 60,
            Next::Go => 0,
            Next::Result => 250,
        };
        if now < *self.since.get_or_insert(now) + steady {
            return (Step::Look, false);
        }
        (self.last, self.since) = (c, None);
        let middle = Step::Click(0.5, 0.5);
        let (next, step, scored) = match self.next {
            Next::Ready => (Next::Go, Step::Look, false),
            Next::Go => (Next::Result, middle, true),
            Next::Result => (Next::Ready, middle, false),
        };
        self.next = next;
        (step, scored)
    }
}

/// What stands out from the background and is about as wide as high.
fn shapes(f: &Small) -> Vec<Blob> {
    let Some(back) = f.color() else { return Vec::new() };
    let small = (f.w.min(f.h) / 30).pow(2).max(9);
    let mut all = blobs(f.px.iter().map(|c| differ(*c, back)).collect(), f.w);
    all.retain(|b| b.size() >= small && b.compact(1.4));
    all
}

struct Aim {
    /// Was there before the game, such as a button for the sound.
    before: Vec<Blob>,
    seen: Option<Blob>,
    /// The last target clicked, and when.
    hit: Option<(Blob, u64)>,
    /// How often it was clicked again.
    tries: u32,
}

impl Aim {
    fn see(&mut self, now: u64, f: &Small) -> (Step, bool) {
        let all = shapes(f);
        // What is gone, such as the title, no longer hides a target in its place.
        self.before.retain(|o| all.iter().any(|b| o.is(b)));
        let old = |b: &Blob| self.before.iter().any(|o| o.is(b));
        let target = all.iter().copied().filter(|b| !old(b)).max_by_key(Blob::size);
        let seen = std::mem::replace(&mut self.seen, target);
        let Some(b) = target else {
            return (Step::Look, false);
        };
        let go = match &self.hit {
            // The text of the game can come before its first target.
            None => seen.is_some_and(|s| s.near(&b)),
            // The same one again: the click may still be on its way, or it is no target.
            Some((last, at)) if last.near(&b) => now > at + 250 && self.tries < 2,
            Some((last, _)) => b.size() * 4 >= last.size(),
        };
        if !go {
            return (Step::Look, false);
        }
        let again = self.hit.is_some_and(|(last, _)| last.near(&b));
        self.tries = if again { self.tries + 1 } else { 0 };
        self.hit = Some((b, now));
        let (x, y) = f.middle(&b);
        (Step::Click(x, y), !again)
    }
}

/// Quiet for so long: the lights are out, not only between two pictures.
const QUIET: u64 = 80;
/// A tile turns over in less.
const TURN: u64 = 300;
/// A round has fewer changes than this.
const MOST: usize = 600;

#[derive(Default)]
struct Repeat {
    /// Every change since the last round, and when it came.
    seen: Vec<(u64, Small)>,
    /// What lit up in `seen`, once it is quiet.
    lit: Option<Vec<Light>>,
    clicks: VecDeque<(f64, f64)>,
    /// The board with nothing lit, and the tiles clicked on it.
    dark: Option<Small>,
    clicked: Vec<(f64, f64)>,
    one_by_one: bool,
    /// The clicks are for tiles whose click got lost.
    mending: bool,
    /// Do nothing before.
    next: u64,
    /// The longest time from one light to the next.
    gap: u64,
    /// The length of the last round, and how many rounds in a row were one longer.
    length: usize,
    grew: u32,
}

/// Tiles that lit up at the same moment.
#[derive(Debug, Clone, PartialEq)]
struct Light {
    at: u64,
    tiles: Vec<(f64, f64)>,
}

impl Repeat {
    fn see(&mut self, now: u64, f: &Small) -> (Step, bool) {
        const PACE: u64 = 50;
        // The tile that was clicked can light up too: look away for a moment.
        const AWAY: u64 = 400;
        let look = (Step::Look, false);
        if now < self.next {
            return look;
        }
        if let Some((x, y)) = self.clicks.pop_front() {
            // An advertisement can unfold over the board. A tile that was clicked may look different.
            let as_seen = self.dark.as_ref().is_some_and(|d| !differ(d.at(x, y), f.at(x, y)));
            if !as_seen && !self.clicked.contains(&(x, y)) {
                return (Step::End("something covers the game".into()), false);
            }
            self.clicked.push((x, y));
            let last = self.clicks.is_empty();
            self.next = now + if last { AWAY } else { PACE };
            return (Step::Click(x, y), last && !std::mem::take(&mut self.mending));
        }
        let quiet = match self.seen.last_mut() {
            Some((at, last)) if last.same(f) => {
                // The end of a slow fade.
                last.clone_from(f);
                now - *at
            }
            _ => {
                // All of it changed at once: a new board, or the game says well done.
                if self.seen.last().is_some_and(|(_, last)| most(&last.unlike(f))) {
                    self.seen.clear();
                }
                if self.seen.len() == MOST {
                    self.seen.remove(0);
                }
                self.seen.push((now, f.clone()));
                self.lit = None;
                return look;
            }
        };
        if quiet < QUIET {
            return look;
        }
        let lit = self.lit.get_or_insert_with(|| {
            // One after another, the last tile of a round can be its first: compare with the round before.
            let board = match &self.dark {
                Some(d) if self.one_by_one => tiles(f.unlike(d), f.w).is_empty(),
                _ => is_board(&self.seen, f),
            };
            if board { lights(&self.seen, f) } else { Vec::new() }
        });
        let Some(last) = lit.last().cloned() else {
            // Some tiles stay lit after their click and others do not: those clicks got lost.
            if quiet > 1200
                && let Some(d) = self.dark.as_ref().filter(|_| !self.one_by_one)
            {
                let lost = |&(x, y): &(f64, f64)| !differ(d.at(x, y), f.at(x, y));
                let lost: Vec<_> = self.clicked.iter().copied().filter(lost).collect();
                // Nothing but clicked tiles is lit, or it is the next board.
                let clicked = |b: &Blob| self.clicked.iter().any(|&(x, y)| b.holds(f, x, y));
                let lit = tiles(f.unlike(d), f.w);
                if lit.len() + lost.len() == self.clicked.len() && !lit.is_empty() && lit.iter().all(clicked) {
                    self.mending = !lost.is_empty();
                    self.clicks = lost.into();
                    self.clicked.clear();
                }
            }
            return look;
        };
        if last.tiles.len() > 1 {
            // They light up together: what came long before is left from the last round.
            lit.retain(|l| l.at + 2 * TURN > last.at);
        }
        let n = lit.len();
        for two in lit.windows(2) {
            self.gap = self.gap.max(two[1].at - two[0].at);
        }
        let one_more = n == self.length + 1;
        if last.tiles.len() > 1 && quiet < 200 {
            return look; // the tiles have only just turned back
        }
        let wait = if last.tiles.len() > 1 || (one_more && self.grew >= 2) {
            0
        } else if self.gap == 0 {
            1500
        } else {
            self.gap * 3 / 2
        };
        if now < last.at + wait {
            return look;
        }
        self.grew = if one_more { self.grew + 1 } else { 0 };
        self.length = n;
        self.one_by_one = lit.iter().all(|l| l.tiles.len() == 1);
        self.clicks = lit.drain(..).flat_map(|l| l.tiles).collect();
        self.clicked.clear();
        self.dark = Some(f.clone());
        self.lit = None;
        self.seen.clear();
        look
    }
}

/// The board with nothing lit is the first picture that stood still and comes back; `now` is that one, or a tile is lit.
fn is_board(seen: &[(u64, Small)], now: &Small) -> bool {
    let stood = |i: usize| seen.get(i + 1).is_some_and(|next| next.0 >= seen[i].0 + QUIET);
    let back = |i: usize| (i + 2..seen.len()).find(|&j| seen[j].1.same(&seen[i].1));
    let first = (0..seen.len()).filter(|&i| stood(i)).find_map(|i| Some((i, back(i)?)));
    first.is_some_and(|(i, j)| seen[i].1.same(now) || seen[j].1.same(now))
}

/// A tile that is on.
struct On {
    /// Where it was seen at its largest.
    b: Blob,
    /// How bright it was at most, and how dark it became after that.
    most: u32,
    low: u32,
    /// Its place in the lights: which one, and which tile of it. None: it was on from the start.
    light: Option<(usize, usize)>,
}

/// What lit up and went out again, when `dark` is the board now. One tile can light up while another still fades,
/// and a tile that turns over is seen in parts first.
fn lights(seen: &[(u64, Small)], dark: &Small) -> Vec<Light> {
    let mut out: Vec<Light> = Vec::new();
    let mut on: Vec<On> = Vec::new();
    for (i, (at, f)) in seen.iter().enumerate() {
        let unlike = f.unlike(dark);
        on.retain(|o| o.b.cells_in(&unlike, f.w) > NOISE / 4);
        let mut new = Vec::new();
        for b in tiles(unlike, f.w) {
            let bright = f.unlike_at(dark, &b);
            let then = seen[i..].iter().take_while(|(t, _)| *t <= at + QUIET).last();
            let stays = then.is_some_and(|(_, f)| f.unlike_at(dark, &b) * 10 > bright * 9);
            let light = (i > 0).then_some((out.len(), new.len()));
            let Some(o) = on.iter_mut().find(|o| o.b.touches(&b)) else {
                if i > 0 && !stays {
                    continue;
                }
                new.extend(light.map(|_| f.middle(&b)));
                on.push(On {
                    b,
                    most: bright,
                    low: bright,
                    light,
                });
                continue;
            };
            if b.size() > o.b.size() {
                o.b = b;
                match o.light {
                    Some((l, t)) if l == out.len() => new[t] = f.middle(&b),
                    Some((l, t)) => out[l].tiles[t] = f.middle(&b),
                    None => {}
                }
            }
            // It faded and lights up again: the same tile twice. One that turns over does so too, but at once or not for long.
            let faded = o.low * 10 < o.most * 7 && bright > o.low + o.most / 5;
            let later = o.light.is_none_or(|(l, _)| l < out.len() && *at > out[l].at + TURN);
            if faded && later && stays {
                new.extend(light.map(|_| f.middle(&b)));
                (o.light, o.most, o.low) = (light, bright, bright);
            } else if bright >= o.most {
                (o.most, o.low) = (bright, bright);
            } else {
                o.low = o.low.min(bright);
            }
        }
        if !new.is_empty() {
            out.push(Light { at: *at, tiles: new });
        }
    }
    out
}

/// The shapes in `on` that can be tiles.
fn tiles(on: Vec<bool>, w: usize) -> Vec<Blob> {
    let mut all = blobs(on, w);
    let largest = all.iter().map(Blob::size).max().unwrap_or(0);
    all.retain(|b| b.cells > NOISE && b.size() * 2 > largest && b.compact(2.0));
    all
}

fn most(on: &[bool]) -> bool {
    on.iter().filter(|d| **d).count() * 10 > on.len() * 6
}

/// The area of the game around its start, in pixels of the frame of size `frame`.
pub fn find<T: Transport>(client: &mut Client<T>, job: &Job, frame: [f64; 2]) -> Result<[f64; 4], String> {
    let [w, h] = frame;
    let all = Small::new(&client.look(job.seq, [0.0, 0.0, w, h])?);
    let area = all.panel(job.at.0 / w, job.at.1 / h);
    let [x1, y1, x2, y2] = area.ok_or("there is no game panel at that place")?;
    Ok([(x1 * w).ceil(), (y1 * h).ceil(), (x2 * w).floor(), (y2 * h).floor()])
}

/// Watch and click until the game is over. `on`: the same app is still in front.
pub fn run<T: Transport>(
    client: &mut Client<T>,
    job: &Job,
    area: [f64; 4],
    on: impl Fn() -> bool,
) -> Result<String, String> {
    let [x1, y1, x2, y2] = area;
    let begun = Instant::now();
    let mut player = None;
    let mut looks = 0;
    loop {
        if client.poll_user()? != Decision::Ignore || client.stopped() {
            return Err("you took over the mouse or keyboard".into());
        }
        if !on() {
            return Err("another window came to the front".into());
        }
        let f = Small::new(&client.look(job.seq, area)?);
        looks += 1;
        let Some(player) = &mut player else {
            player = Some(Player::new(job.kind, job.times, &f, !job.running));
            if !job.running {
                // A model can miss a target of this size; its place is known better here.
                let target = shapes(&f).into_iter().max_by_key(Blob::size);
                let (x, y) = match target.filter(|_| job.kind == Kind::Aim).map(|b| f.middle(&b)) {
                    Some((x, y)) => (x1 + x * (x2 - x1), y1 + y * (y2 - y1)),
                    None => job.at,
                };
                client.click(job.seq, x, y)?;
            }
            continue;
        };
        match player.see(begun.elapsed().as_millis() as u64, &f) {
            Step::Look => std::thread::sleep(Duration::from_millis(2)),
            Step::Click(x, y) => client.click(job.seq, x1 + x * (x2 - x1), y1 + y * (y2 - y1))?,
            Step::End(how) => {
                let each = begun.elapsed().as_millis() / looks;
                return Ok(format!("{how} ({each} ms per look)"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLUE: Color = [43, 135, 209];
    const WHITE: Color = [255; 3];

    fn plain(c: Color) -> Small {
        Small {
            w: 300,
            h: 200,
            px: vec![c; 300 * 200],
        }
    }

    fn with(mut f: Small, boxes: &[[usize; 4]], c: Color) -> Small {
        for &[x, y, w, h] in boxes {
            for row in y..y + h {
                f.px[row * f.w + x..][..w].fill(c);
            }
        }
        f
    }

    fn tile(i: usize) -> [usize; 4] {
        [80 + i % 3 * 45, 30 + i / 3 * 45, 40, 40]
    }

    fn hit(x: f64, y: f64) -> Option<usize> {
        let (x, y) = ((x * 300.0) as usize, (y * 200.0) as usize);
        (0..9).find(|&i| {
            let [l, t, w, h] = tile(i);
            (l..l + w).contains(&x) && (t..t + h).contains(&y)
        })
    }

    #[test]
    fn the_line() {
        let read = |l| parse(l, [1000.0; 2], [1280.0, 800.0], 7).unwrap();
        let j = read("play aim 30 500 300").unwrap();
        assert_eq!(
            (j.kind, j.times, j.at, j.running),
            (Kind::Aim, 30, (640.0, 240.0), false)
        );
        assert!(read("play repeat 5 1 1 running").unwrap().running);
        assert_eq!(parse("press #1", [1.0; 2], [1.0; 2], 0), None);
        for bad in [
            "play chess 3 1 1",
            "play aim 3 1",
            "play aim 0 1 1",
            "play aim 3 nan 1",
            "play aim 3 1 1001",
            "play aim 3 1 1 1",
        ] {
            assert!(read(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn finds_the_panel_around_the_start_button() {
        // A white page with the blue panel, an advertisement under it, and a yellow button with dark text.
        let page = with(plain(WHITE), &[[0, 40, 290, 100]], BLUE);
        let page = with(page, &[[60, 145, 150, 40]], [240, 120, 20]);
        let page = with(page, &[[130, 100, 40, 12]], [255, 209, 84]);
        let page = with(page, &[[140, 104, 20, 4]], [40, 40, 40]);
        let [x1, y1, x2, y2] = page.panel(0.5, 0.53).unwrap();
        let px = [x1 * 300.0, y1 * 200.0, x2 * 300.0, y2 * 200.0].map(|v| v.round() as i32);
        assert_eq!(px, [0, 40, 290, 140]);
    }

    #[test]
    fn reacts_to_the_signal_only() {
        let (red, green) = ([206, 38, 54], [75, 219, 106]);
        let mut p = Player::new(Kind::React, 2, &plain(BLUE), true);
        let mut clicks = Vec::new();
        let (mut shown, mut from) = (red, 0);
        for now in (0..20_000).step_by(8) {
            if shown == red && now > from + 2000 {
                (shown, from) = (green, now);
            }
            match p.see(now, &plain(shown)) {
                Step::Click(..) => {
                    clicks.push((shown, now - from));
                    (shown, from) = (if shown == green { BLUE } else { red }, now);
                }
                Step::End(how) => {
                    assert_eq!(how, "2 reactions, all of them");
                    let on: Vec<_> = clicks.iter().map(|c| c.0).collect();
                    assert_eq!(on, [green, BLUE, green]);
                    assert_eq!(clicks[0].1, 0, "in the first picture of it");
                    return;
                }
                Step::Look => {}
            }
        }
        panic!("never ended: {clicks:?}");
    }

    #[test]
    fn hits_every_target_once_and_no_button() {
        let sound = [5, 170, 20, 18];
        let page = with(plain(BLUE), &[sound, [130, 50, 40, 40]], WHITE);
        let mut p = Player::new(Kind::Aim, 5, &page, true);
        let spots = [[20, 20], [200, 100], [60, 120], [240, 10], [100, 60]];
        let (mut n, mut at) = (0, 0);
        for now in (0..10_000).step_by(8) {
            // The old target is still there for 30 ms after a click.
            let shown = if n > 0 && now < at + 30 { n - 1 } else { n };
            let mut f = with(plain(BLUE), &[sound, [140, 5, 6, 8]], WHITE);
            if let Some([x, y]) = spots.get(shown) {
                f = with(f, &[[*x, *y, 40, 40]], WHITE);
            }
            match p.see(now, &f) {
                Step::Click(x, y) => {
                    let [l, t] = spots[n];
                    let hit = ((x * 300.0).round() as usize, (y * 200.0).round() as usize);
                    assert_eq!(hit, (l + 20, t + 20));
                    (n, at) = (n + 1, now);
                }
                Step::End(how) => return assert_eq!((n, how.as_str()), (5, "5 targets, all of them")),
                Step::Look => {}
            }
        }
        panic!("never ended after {n}");
    }

    /// `rounds`: the lights of each round, every light a set of tiles. `stays`: a clicked tile stays lit.
    /// `overlap`: a tile lights up while the one before still fades.
    fn play_memory(rounds: &[Vec<Vec<usize>>], stays: bool, overlap: bool) {
        let board = with(plain(BLUE), &(0..9).map(tile).collect::<Vec<_>>(), [37, 115, 193]);
        let light = |t: &[usize]| with(board.clone(), &t.iter().map(|&i| tile(i)).collect::<Vec<_>>(), WHITE);
        let mut p = Player::new(Kind::Repeat, rounds.len() as u32, &plain(BLUE), true);
        let (mut round, mut from) = (0, 0);
        let mut clicked: Vec<usize> = Vec::new();
        for now in (0..100_000).step_by(8) {
            let Some(lights) = rounds.get(round) else {
                match p.see(now, &board) {
                    Step::End(how) => return assert!(how.ends_with("rounds, all of them"), "{how}"),
                    step => panic!("{step:?} after the last round"),
                }
            };
            let t = now - from;
            let i = (t.saturating_sub(700) / 800) as usize;
            let showing = t >= 700 && i < lights.len();
            // On the real page the next tile lights up before the last one is dark.
            let twice = lights.get(i + 1) == lights.get(i);
            let lit_for = match overlap {
                true if twice => 770,
                true => 800,
                false => 500,
            };
            let f = if showing && overlap && i > 0 && t - 700 - 800 * i as u64 <= 60 && lights[i] != lights[i - 1] {
                let old = with(board.clone(), &[tile(lights[i - 1][0])], [146, 173, 213]);
                with(old, &[tile(lights[i][0])], WHITE)
            } else if showing && (t - 700) % 800 < lit_for {
                light(&lights[i])
            } else if stays {
                light(&clicked)
            } else {
                board.clone()
            };
            match p.see(now, &f) {
                Step::Click(x, y) => {
                    clicked.push(hit(x, y).expect("a tile"));
                    let want = lights.concat();
                    assert_eq!(clicked, want[..clicked.len()], "round {round}");
                    if clicked.len() == want.len() {
                        clicked.clear();
                        (round, from) = (round + 1, now);
                    }
                }
                Step::End(how) => panic!("ended in round {round}: {how}"),
                Step::Look => {}
            }
        }
        panic!("never ended, round {round}");
    }

    #[test]
    fn repeats_a_growing_sequence_also_with_one_tile_twice() {
        let all = [4, 4, 0, 8, 8, 1];
        let rounds: Vec<_> = (1..=6).map(|n| all[..n].iter().map(|&t| vec![t]).collect()).collect();
        play_memory(&rounds, false, false);
        play_memory(&rounds, false, true);
    }

    #[test]
    fn never_clicks_what_covers_the_board() {
        let board = with(plain(BLUE), &(0..9).map(tile).collect::<Vec<_>>(), [37, 115, 193]);
        let lit = with(board.clone(), &[tile(7), tile(8)], WHITE);
        let ad = with(board.clone(), &[[40, 110, 200, 90]], [240, 120, 20]);
        let mut p = Player::new(Kind::Repeat, 5, &board, false);
        for now in (0..20_000).step_by(8) {
            let f = match now {
                500..1500 => &lit,
                1590.. => &ad,
                _ => &board,
            };
            match p.see(now, f) {
                Step::Click(..) => assert!(now < 1590, "clicked the advertisement"),
                Step::End(_) => return,
                Step::Look => {}
            }
        }
        panic!("never ended");
    }

    #[test]
    fn clicks_all_tiles_that_lit_up_together() {
        play_memory(
            &[vec![vec![0, 4, 5]], vec![vec![1, 2, 3, 8]], vec![vec![0, 1, 3, 6, 7]]],
            true,
            false,
        );
    }
}
