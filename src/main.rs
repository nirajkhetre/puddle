#![windows_subsystem = "windows"]
//! puddle: a liquid taskbar, tools drawer and desktop widgets. No browser engine, and nothing is injected into Explorer.
mod gfx;
mod sys;
mod tools;
use gfx::*;
use std::{cell::RefCell, collections::{HashMap, HashSet}, io::Write, sync::mpsc, time::Instant};
use sys::{App as AppSlot, *};
use tools::*;
use windows::{
    Win32::{
        Foundation::*,
        Graphics::{Dwm::DwmFlush, Gdi::*},
        System::{Com::*, Diagnostics::Debug::MessageBeep, LibraryLoader::GetModuleHandleW, Threading::*},
        UI::{Accessibility::*, Controls::WM_MOUSELEAVE, HiDpi::*, Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
    core::*,
};

const BAR_H: f32 = 56.;
const GAP: f32 = 10.; // under the bar, and between its puddles
const STRIP: f32 = 150.; // what is drawn while the drawer is closed: the bar plus room for labels
const M: f32 = 28.; // clear margin around a card, for its shadow and wobble
const PANEL: (f32, f32) = (740., 560.);
const THUMB: f32 = 122.; // height of a window preview
const ROW: f32 = 35.; // height of a menu line
const BEAT: f32 = 0.04; // seconds between frames when only music moves the water
const WM_NEWS: u32 = WM_APP + 1;
const WM_WINDOWS: u32 = WM_APP + 2;
const WM_BAR: u32 = WM_APP + 3;

pub fn home() -> std::path::PathBuf {
    let d = std::env::var("PUDDLE_HOME").unwrap_or_else(|_| std::env::var("APPDATA").unwrap_or_default() + r"\puddle");
    let _ = std::fs::create_dir_all(&d);
    d.into()
}
pub fn log(s: &str) {
    eprintln!("{s}");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(home().join("puddle.log")) {
        let _ = writeln!(f, "{s}");
    }
}

/// With PUDDLE_TRACE set, logs how long after launch each step was reached.
pub fn trace(step: &str) {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let t = START.get_or_init(Instant::now).elapsed().as_millis();
    if std::env::var_os("PUDDLE_TRACE").is_some() { log(&format!("{t:>5} ms  {step}")); }
}

#[derive(Clone, Copy, Default)]
struct Spring { p: f32, v: f32, to: f32 }
impl Spring {
    fn at(p: f32) -> Self { Spring { p, v: 0., to: p } }
    /// Moves toward `to`; returns true while still moving. Small fixed steps keep it stable at any frame rate.
    fn step(&mut self, dt: f32, stiff: f32, damp: f32, eps: f32) -> bool {
        let n = (dt * 240.).ceil().max(1.);
        let h = dt / n;
        for _ in 0..n as u32 {
            self.v += ((self.to - self.p) * stiff - self.v * damp) * h;
            self.p += self.v * h;
        }
        if (self.to - self.p).abs() < eps && self.v.abs() < eps * 20. {
            self.p = self.to;
            self.v = 0.;
            return false;
        }
        true
    }
}
fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
fn ease(t: f32) -> f32 { let t = t.clamp(0., 1.); t * t * (3. - 2. * t) }

/// How well a typed query matches a name; None is no match. Word starts and runs of letters count most.
fn fuzzy(q: &str, name: &str) -> Option<i32> {
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let (mut at, mut score, mut last) = (0, 0, None::<usize>);
    for c in q.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let next = (at..n.len()).find(|&i| n[i] == c)?;
        let start = (at..n.len()).find(|&i| n[i] == c && (i == 0 || !n[i - 1].is_alphanumeric()));
        let run = last.is_some_and(|l| next == l + 1);
        let i = if run { next } else { start.unwrap_or(next) };
        score += if run { 9 } else if i == 0 { 10 } else if start == Some(i) { 8 } else { 1 };
        last = Some(i);
        at = i + 1;
    }
    Some(score * 4 - n.len() as i32)
}

#[derive(Default, Clone, PartialEq, Debug)]
struct Config { chips: Vec<Tool>, cards: Vec<(Tool, f32, f32, bool)>, replace: bool, used: HashMap<String, u32>, minutes: u32, pins: Option<Vec<AppSlot>> }
impl Config {
    fn first_run(screen: (f32, f32)) -> Self {
        Config {
            chips: vec![Tool::Music, Tool::Volume, Tool::Battery, Tool::Clock],
            cards: vec![(Tool::Clock, screen.0 - 520., 70., false)],
            minutes: 25,
            ..Default::default()
        }
    }
    fn parse(s: &str) -> Self {
        let mut c = Config { minutes: 25, ..Default::default() };
        for line in s.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            match k {
                "chip" => c.chips.extend(Tool::parse(v)),
                "card" => {
                    let f: Vec<&str> = v.split(',').collect();
                    if let [t, x, y, fl] = f[..] {
                        if let (Some(t), Ok(x), Ok(y)) = (Tool::parse(t), x.parse(), y.parse()) { c.cards.push((t, x, y, fl == "1")); }
                    }
                }
                "replace" => c.replace = v == "1",
                "pins" => c.pins = Some(vec![]),
                "pin" => if let [id, name, open] = v.split('|').collect::<Vec<_>>()[..] {
                    c.pins.get_or_insert_default().push(AppSlot { id: id.into(), name: name.into(), open: open.into(), pinned: true, wins: vec![] });
                }
                "minutes" => c.minutes = v.parse().unwrap_or(25).clamp(1, 180),
                "used" => if let Some((n, id)) = v.split_once(',') { c.used.insert(id.into(), n.parse().unwrap_or(1)); }
                _ => {}
            }
        }
        c
    }
    fn text(&self) -> String {
        let mut s = format!("replace={}\nminutes={}\n", self.replace as u8, self.minutes);
        // Absent until the first change; until then the pins come from the Windows taskbar.
        if let Some(p) = &self.pins {
            s += "pins=own\n";
            for a in p { s += &format!("pin={}|{}|{}\n", a.id, a.name.replace('|', " "), a.open); }
        }
        for t in &self.chips { s += &format!("chip={}\n", t.name()); }
        for (t, x, y, f) in &self.cards { s += &format!("card={},{x:.0},{y:.0},{}\n", t.name(), *f as u8); }
        let mut u: Vec<_> = self.used.iter().collect();
        u.sort();
        for (id, n) in u { s += &format!("used={n},{id}\n"); }
        s
    }
    fn save(&self) {
        let (p, t) = (home().join("puddle.txt"), home().join("puddle.tmp"));
        if let Err(e) = std::fs::write(&t, self.text()).and_then(|_| std::fs::rename(&t, &p)) { log(&format!("could not save settings: {e}")); }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Slot { Start, App(usize), Chip(usize), Tray }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit { None, Body, Slot(Slot), Tile(Tool), Entry(usize), Replace, Startup, Quit, Bubble, Peek(usize), PeekClose(usize), Menu(usize) }
/// What the drop above the bar is showing. It is one drop that changes shape, not three popups.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Bubble { Label, Peek, Menu }
#[derive(Clone, Copy, PartialEq, Debug)]
enum Act { Open, Pin, Close }
struct Item { key: String, slot: Slot, b: R }
#[derive(Default, Clone, Copy)]
struct Anim { x: Spring, grow: Spring, hover: Spring, hop: Spring }

struct Card {
    tool: Tool, hwnd: HWND, surf: Option<Surface>, x: f32, y: f32, float: bool, off: (Spring, Spring), size: Spring, level: Spring, slosh: f32,
    press: Option<(i32, i32)>, grab: Option<(f32, f32)>, masks: Option<(Mask, Mask)>, shown: String, morph: f32, ripples: Vec<[f32; 4]>,
    dirty: bool, dying: bool,
}
impl Card {
    fn view(&self) -> R { let (w, h) = self.tool.card(); r(0., 0., w + 2. * M, h + 2. * M) }
    fn body(&self) -> R {
        let (w, h) = self.tool.card();
        let k = self.size.p.max(0.);
        r(M + w * (1. - k) / 2. + self.off.0.p, M + h * (1. - k) / 2. + self.off.1.p, w * k, h * k)
    }
    /// Move it. The liquid lags behind the hand and catches up.
    fn carry(&mut self, x: f32, y: f32) {
        let (dx, dy) = (x - self.x, y - self.y);
        self.off.0.p = (self.off.0.p - dx).clamp(-15., 15.);
        self.off.1.p = (self.off.1.p - dy).clamp(-15., 15.);
        self.slosh = (self.slosh + (dx.abs() + dy.abs()) * 0.006).min(0.8);
        (self.x, self.y, self.dirty) = (x, y, true);
    }
}

#[derive(PartialEq, Clone, Copy)]
enum Pace { Still, Slow, Full }

struct App {
    g: Gfx, hwnd: HWND, surf: Option<Surface>, sys: Sys, live: Live, cfg: Config, win_h: f32,
    pins: Vec<AppSlot>, apps: Vec<AppSlot>, front: isize, anims: HashMap<String, Anim>, edges: [(Spring, Spring); 3], ripples: Vec<[f32; 4]>,
    hover: Option<String>, label: Spring, label_text: String, label_x: Spring,
    bubble: Bubble, bub: (Spring, Spring), bub_in: f32, thumbs: Vec<(isize, f32)>, peeks: Vec<Option<Peek>>, startup: bool, mouse: (f32, f32), press: Option<(Hit, f32, f32)>,
    open: Spring, query: String, entries: Vec<Entry>, found: Vec<usize>, pick: usize, scroll: Spring, asked: HashSet<String>,
    cards: Vec<Card>, ask: Option<mpsc::Sender<Ask>>, news: Option<mpsc::Receiver<News>>,
    time: f32, last: Instant, dirty: bool, seen: String, region: (i32, i32, i32, bool), before: RECT, guarded: bool, peek: f32, tracking: bool, quake: f32,
    pace: Pace, scans: (u32, f32), slow: (u32, f32), // window scans and music frames: how many, and seconds spent
    spent: [f32; 4], // moving frames, then seconds in motion, drawing and waiting for the screen
}

thread_local! { static APP: RefCell<Option<App>> = const { RefCell::new(None) }; }

impl App {
    fn new(g: Gfx, cfg: Config, (pins, apps): (Vec<AppSlot>, Vec<AppSlot>)) -> App {
        let win_h = (PANEL.1 + BAR_H + GAP + 60.).min(g.screen.1 - 8.);
        let mid = Spring::at(g.screen.0 / 2.);
        let mut a = App {
            hwnd: HWND::default(), surf: None, sys: Sys::new(), live: Live::default(), win_h, pins, apps, front: 0, anims: HashMap::new(),
            edges: [(mid, mid); 3], ripples: vec![], hover: None, label: Spring::default(), label_text: String::new(), label_x: Spring::default(),
            bubble: Bubble::Label, bub: Default::default(), bub_in: 0., thumbs: vec![], peeks: vec![], startup: false,
            mouse: (-1., -1.), press: None, open: Spring::default(), query: String::new(), entries: vec![], found: vec![], pick: 0,
            scroll: Spring::default(), asked: HashSet::new(), cards: vec![], ask: None, news: None, time: 0., last: Instant::now(), dirty: true,
            seen: String::new(), region: (0, 0, 0, false), before: RECT::default(), guarded: false, peek: 0., tracking: false, quake: 0., pace: Pace::Still, scans: (0, 0.), slow: (0, 0.), spent: [0.; 4], g, cfg,
        };
        a.live.timer_total = a.cfg.minutes as f32 * 60.;
        a.live.timer_left = a.live.timer_total;
        a.sys.read(&mut a.live);
        a
    }
    fn bar_y(&self) -> f32 { self.win_h - GAP - BAR_H }

    // ---- layout ----
    fn layout(&self) -> (Vec<Item>, [R; 3]) {
        let mut groups: [Vec<(String, Slot, f32)>; 3] = Default::default();
        groups[0].push(("start".into(), Slot::Start, BAR_H));
        for (i, a) in self.apps.iter().enumerate() { groups[1].push((format!("app:{}", a.id), Slot::App(i), 48.)); }
        for (i, t) in self.cfg.chips.iter().enumerate() { groups[2].push((format!("chip:{}", t.name()), Slot::Chip(i), t.chip_width(&self.g, &self.live))); }
        if self.cfg.replace { groups[2].push(("tray".into(), Slot::Tray, 36.)); }
        let pad = [0., 8., 8.];
        let wide: Vec<f32> = (0..3).map(|i| if groups[i].is_empty() { 0. } else { groups[i].iter().map(|g| g.2).sum::<f32>() + pad[i] * 2. }).collect();
        let total: f32 = wide.iter().sum::<f32>() + GAP * wide.iter().filter(|w| **w > 0.).count().saturating_sub(1) as f32;
        let (mut x, y) = ((self.g.screen.0 - total) / 2., self.bar_y());
        let (mut items, mut rects) = (vec![], [R::default(); 3]);
        for (i, g) in groups.into_iter().enumerate() {
            rects[i] = r(x, y, wide[i], BAR_H);
            let mut at = x + pad[i];
            for (key, slot, w) in g { items.push(Item { key, slot, b: r(at, y, w, BAR_H) }); at += w; }
            if wide[i] > 0. { x += wide[i] + GAP; }
        }
        (items, rects)
    }
    fn panel(&self) -> R {
        let h = PANEL.1.min(self.bar_y() - 20.);
        r((self.g.screen.0 - PANEL.0) / 2., self.bar_y() - 14. - h, PANEL.0, h)
    }
    fn grid(&self) -> R {
        let p = self.panel();
        let top = if self.query.is_empty() { 206. } else { 80. };
        r(p.x + 28., p.y + top, p.w - 56., p.h - top - 56.)
    }
    fn cell(&self, n: usize) -> R {
        let g = self.grid();
        r(g.x + (n % 8) as f32 * g.w / 8., g.y + (n / 8) as f32 * 88. - self.scroll.p, g.w / 8., 88.)
    }
    fn tile(&self, i: usize) -> R {
        let p = self.panel();
        let w = (p.w - 56. - 50.) / 6.;
        r(p.x + 28. + i as f32 * (w + 10.), p.y + 80., w, 84.)
    }
    fn footer(&self) -> (R, R, R) {
        let p = self.panel();
        (r(p.x + 22., p.y + p.h - 48., 236., 34.), r(p.x + 268., p.y + p.h - 48., 190., 34.), r(p.x + p.w - 96., p.y + p.h - 48., 74., 34.))
    }
    fn hit(&self, x: f32, y: f32) -> Hit {
        if self.open.to > 0.5 && self.panel().has(x, y) {
            if self.query.is_empty() {
                for (i, t) in ALL.into_iter().enumerate() { if self.tile(i).has(x, y) { return Hit::Tile(t); } }
            }
            if self.grid().has(x, y) {
                for n in 0..self.found.len() { if self.cell(n).has(x, y) { return Hit::Entry(n); } }
            }
            let (rep, start, quit) = self.footer();
            return if rep.has(x, y) { Hit::Replace } else if start.has(x, y) { Hit::Startup } else if quit.has(x, y) { Hit::Quit } else { Hit::Body };
        }
        if self.hover.is_some() && self.bubble != Bubble::Label && self.open.to < 0.5 {
            let b = self.bubble_box();
            if b.has(x, y) {
                if self.bubble == Bubble::Menu { return self.menu().iter().enumerate().find(|(i, _)| self.row(*i).has(x, y)).map_or(Hit::Bubble, |(i, _)| Hit::Menu(i)); }
                for (i, (_, t)) in self.thumb_boxes().into_iter().enumerate() {
                    if r(t.x + t.w - 22., t.y - 24., 26., 24.).has(x, y) { return Hit::PeekClose(i); }
                    if r(t.x - 5., t.y - 24., t.w + 10., t.h + 30.).has(x, y) { return Hit::Peek(i); }
                }
                return Hit::Bubble;
            }
            // The gap between the bar and the bubble, so the pointer can cross it.
            if x >= b.x && x < b.x + b.w && y >= b.y && y < self.bar_y() - 4. { return Hit::Bubble; }
        }
        if y < self.bar_y() - 4. { return Hit::None; }
        self.layout().0.into_iter().find(|i| i.b.has(x, i.b.cy())).map_or(Hit::None, |i| Hit::Slot(i.slot))
    }

    // ---- the drop above the bar ----
    /// The app the bubble belongs to.
    fn owner(&self) -> Option<usize> { let id = self.hover.as_deref()?.strip_prefix("app:")?; self.apps.iter().position(|a| a.id == id) }
    fn menu(&self) -> Vec<(Act, String)> {
        let Some(a) = self.owner().map(|i| &self.apps[i]) else { return vec![] };
        let mut m = vec![(Act::Open, if a.wins.is_empty() { "Open" } else { "New window" }.to_string()), (Act::Pin, if a.pinned { "Unpin from bar" } else { "Keep on bar" }.into())];
        if !a.wins.is_empty() { m.push((Act::Close, if a.wins.len() == 1 { "Close window".into() } else { format!("Close {} windows", a.wins.len()) })); }
        m
    }
    /// Where the bubble is heading. Clicks and contents use this; only the liquid itself takes its time getting there.
    fn bubble_box(&self) -> R {
        let (w, h) = (self.bub.0.to, self.bub.1.to);
        let x = self.label_x.to.clamp(w / 2. + 12., self.g.screen.0 - w / 2. - 12.);
        r(x - w / 2., self.bar_y() - 33.5 - h, w, h)
    }
    fn row(&self, i: usize) -> R { let b = self.bubble_box(); r(b.x + 8., b.y + 8. + i as f32 * ROW, b.w - 16., ROW) }
    fn thumb_boxes(&self) -> Vec<(isize, R)> {
        let b = self.bubble_box();
        let mut x = b.x + 14.;
        self.thumbs.iter().map(|(h, w)| { let t = r(x, b.y + 34., *w, THUMB); x += w + 14.; (*h, t) }).collect()
    }
    fn show_bubble(&mut self, b: Bubble) {
        self.bubble = b;
        self.peeks.clear();
        self.thumbs.clear();
        let (w, h) = match b {
            Bubble::Label => (text_width(&self.g, &self.label_text, 13.5, 600, 100).min(280.) + 28., 31.),
            Bubble::Menu => { let m = self.menu(); (m.iter().map(|m| text_width(&self.g, &m.1, 14., 600, 100)).fold(0., f32::max) + 78., m.len() as f32 * ROW + 16.) }
            Bubble::Peek => {
                let mut full = 14.;
                for h in self.owner().map(|i| self.apps[i].wins.clone()).unwrap_or_default() {
                    let w = (THUMB * aspect(h)).clamp(104., 236.);
                    if full + w + 14. > self.g.screen.0 - 40. { break; } // more windows than fit: the click on the icon still cycles them all
                    self.thumbs.push((h, w));
                    full += w + 14.;
                }
                (full, THUMB + 48.)
            }
        };
        (self.bub.0.to, self.bub.1.to) = (w, h);
        if self.label.p < 0.05 { self.bub = (Spring::at(w), Spring::at(h)); }
        self.bub_in = 0.;
        self.dirty = true;
    }
    fn hide_bubble(&mut self) { self.hover = None; self.peeks.clear(); self.dirty = true; }
    fn run_act(&mut self, act: Act) {
        let Some(i) = self.owner() else { return };
        let app = self.apps[i].clone();
        match act {
            Act::Open => launch(&app.open),
            Act::Close => app.wins.iter().for_each(|w| close(*w)),
            Act::Pin => {
                if app.pinned { self.pins.retain(|p| p.id != app.id); } else { self.pins.push(AppSlot { pinned: true, wins: vec![], ..app.clone() }); }
                self.apps[i].pinned = !app.pinned;
                self.cfg.pins = Some(self.pins.clone());
                self.cfg.save();
                self.apps = apps(&self.apps, &self.pins);
                self.trace_places();
            }
        }
        self.hide_bubble();
    }
    /// The live pictures appear once the drop has reached its size, and go the moment it leaves.
    fn update_peeks(&mut self) {
        let near = |s: &Spring| (s.p - s.to).abs() < 5.;
        let ready = self.bubble == Bubble::Peek && self.hover.is_some() && self.open.to < 0.5 && self.label.p > 0.93 && near(&self.bub.0) && near(&self.bub.1) && near(&self.label_x);
        if !ready { self.peeks.clear(); return; }
        if self.peeks.is_empty() && !self.hwnd.is_invalid() {
            let (s, top) = (self.g.scale, self.g.screen.1 - self.win_h);
            for (h, t) in self.thumb_boxes() {
                let px = |v: f32| (v * s).round() as i32;
                self.peeks.push(if minimised(h) { None } else {
                    let host = make_window(w!("PuddlePeek"), px(t.x), px(t.y + top), px(t.w), px(t.h), true);
                    unsafe { SetWindowLongPtrW(host, GWL_EXSTYLE, GetWindowLongPtrW(host, GWL_EXSTYLE) & !(WS_EX_NOREDIRECTIONBITMAP.0 as isize) | (WS_EX_LAYERED | WS_EX_TRANSPARENT).0 as isize); }
                    Peek::new(host, h, px(t.w), px(t.h))
                });
            }
        }
        for p in self.peeks.iter().flatten() { p.fade(ease(self.bub_in)); }
    }

    // ---- motion ----
    fn step(&mut self, dt: f32) -> Pace {
        let mut moving = false;
        let (items, groups) = self.layout();
        let first = self.anims.is_empty();
        for (i, g) in groups.iter().enumerate() {
            let e = &mut self.edges[i];
            (e.0.to, e.1.to) = (g.x, g.x + g.w);
            if first { (e.0.p, e.1.p) = (g.cx(), g.cx()); }
            moving |= e.0.step(dt, 210., 19., 0.05) | e.1.step(dt, 210., 19., 0.05);
        }
        self.anims.retain(|k, _| items.iter().any(|i| i.key == *k));
        for i in &items {
            let a = self.anims.entry(i.key.clone()).or_insert_with(|| Anim { x: Spring::at(i.b.cx()), grow: Spring { p: 0., v: 0., to: 1. }, ..Default::default() });
            a.x.to = i.b.cx();
            a.hover.to = if self.hover.as_deref() == Some(&i.key) { 1. } else { 0. };
            moving |= a.x.step(dt, 260., 22., 0.05) | a.grow.step(dt, 200., 17., 0.002) | a.hover.step(dt, 420., 24., 0.002) | a.hop.step(dt, 240., 9., 0.05);
        }
        self.label.to = if self.hover.is_some() && self.open.to < 0.5 && (self.bubble != Bubble::Label || !self.label_text.is_empty()) { 1. } else { 0. };
        moving |= self.label.step(dt, 330., 23., 0.002) | self.label_x.step(dt, 420., 32., 0.05);
        moving |= self.bub.0.step(dt, 300., 23., 0.05) | self.bub.1.step(dt, 300., 23., 0.05);
        if self.hover.is_some() && self.label.p > 0.6 && self.bub_in < 1. { self.bub_in = (self.bub_in + dt / 0.18).min(1.); moving = true; }
        moving |= self.open.step(dt, 150., if self.open.to > 0.5 { 17.5 } else { 25. }, 0.0015);
        moving |= self.scroll.step(dt, 300., 32., 0.1);
        self.ripples.iter_mut().for_each(|r| r[2] += dt);
        self.ripples.retain(|r| r[2] < 2.2);
        moving |= !self.ripples.is_empty();
        self.quake *= (-dt * 2.2f32).exp();
        moving |= self.quake > 0.01;

        let chip_music = self.cfg.chips.contains(&Tool::Music);
        // On battery the water stays still, whatever is playing.
        let music = self.live.playing && !self.live.on_battery && (chip_music || self.cards.iter().any(|c| c.tool == Tool::Music));
        self.live.peak = if music { self.live.peak + (self.sys.peak() - self.live.peak) * (dt * 14.).min(1.) } else { 0. };
        self.dirty |= moving || (music && chip_music);

        for c in &mut self.cards {
            let mut m = c.off.0.step(dt, 190., 11., 0.05) | c.off.1.step(dt, 190., 11., 0.05) | c.size.step(dt, 190., 16., 0.002);
            let to = c.tool.level(&self.live);
            if (to - c.level.to).abs() > 0.004 {
                c.slosh = (c.slosh + (to - c.level.to).abs() * 2. + 0.06).min(1.);
                c.level.to = to;
            }
            m |= c.level.step(dt, 70., 9., 0.001);
            c.slosh *= (-dt * 1.5f32).exp();
            m |= c.slosh > 0.012;
            if c.tool == Tool::Clock {
                if c.shown != self.live.time {
                    let v = c.view();
                    if let Ok(new) = self.g.mask(&self.live.time, v.w, v.h - 46., 116.) {
                        c.masks = Some((c.masks.take().map_or(new.clone(), |m| m.1), new));
                        c.morph = 0.;
                    }
                    c.shown = self.live.time.clone();
                }
                if c.morph < 1. { c.morph = (c.morph + dt / 1.1).min(1.); m = true; }
            }
            c.ripples.iter_mut().for_each(|r| r[2] += dt);
            c.ripples.retain(|r| r[2] < 2.2);
            m |= !c.ripples.is_empty() || c.grab.is_some();
            c.dirty |= m || (music && c.tool == Tool::Music);
            moving |= m;
        }
        if moving || music { self.time += dt; }
        if moving { Pace::Full } else if music { Pace::Slow } else { Pace::Still }
    }

    // ---- drawing the bar and drawer ----
    fn bar_scene(&self) -> Scene {
        let mut s = Scene { time: self.time, ripples: self.ripples.clone(), agit: self.live.peak * 0.55 + self.quake, calm: self.open.p.clamp(0., 1.), ..Default::default() };
        let y = self.bar_y();
        for e in &self.edges {
            let w = e.1.p - e.0.p;
            if w > 2. { s.add(r(e.0.p, y, w, BAR_H), 28., 15., 0.); }
        }
        for a in self.apps.iter().filter(|a| a.wins.contains(&self.front)) {
            if let Some(n) = self.anims.get(&format!("app:{}", a.id)) { s.add(r(n.x.p - 13., y + BAR_H - 13., 26., 6.), 3., 1., 0.85); }
        }
        for a in self.anims.values() {
            let h = a.hover.p + a.hop.p.max(0.) * 0.03;
            if h > 0.02 { s.add(r(a.x.p - 25. * h, y + 20. - 10. * h - 25. * h, 50. * h, 50. * h), 25., 24., 0.); }
        }
        let l = self.label.p.clamp(0., 1.1);
        if l > 0.02 {
            let b = self.bubble_now(l);
            s.add(b, (b.h / 2.).min(24.), 17., 0.);
        }
        let t = self.open.p;
        if t > 0.01 {
            let (p, sx) = (self.panel(), self.anims.get("start").map_or(self.g.screen.0 / 2., |a| a.x.p));
            let (w, h) = (mix(40., p.w, ease(t * 1.1) + (t - 1.).max(0.) * 0.5), mix(40., p.h, t));
            let bottom = mix(y + 40., p.y + p.h, ease(t * 2.2));
            let k = t.min(1.);
            // It starts as a dome and flattens into a panel, fed by a stem from the first drop until it breaks off.
            s.add(r(mix(sx, p.cx(), ease(t * 1.15)) - w / 2., bottom - h, w, h), mix(150., 34., ease(k * 1.15)), mix(40., 10., k), 0.);
            let stem = 34. * (1. - ease(k * 1.25));
            if stem > 1. { s.add(r(sx - stem / 2., bottom - 30., stem, y + 40. - bottom + 30.), stem / 2., 44., 0.); }
        }
        s
    }
    fn bar_paint(&self, p: &Painter) {
        for i in &self.layout().0 {
            let Some(a) = self.anims.get(&i.key) else { continue };
            let k = a.grow.p.max(0.) * (1. + 0.15 * a.hover.p);
            let (x, y) = (a.x.p, i.b.cy() - 8. * a.hover.p - a.hop.p.abs());
            match i.slot {
                Slot::Start => {
                    let o = self.open.p.clamp(0., 1.);
                    // Three drops that gather into one as the drawer pours out.
                    for (dx, dy) in [(-6.5, 4.5), (6.5, 4.5), (0., -6.)] {
                        let (q, z) = (1. - o, (4.6 + o * 1.6) * k);
                        p.fill(r(x + dx * q * k - z, y + dy * q * k - z, z * 2., z * 2.), z, if o > 0.5 { p.accent() } else { WHITE });
                    }
                }
                Slot::App(n) => {
                    let app = &self.apps[n];
                    let s = 31. * k;
                    let b = r(x - s / 2., y - s / 2. - 2., s, s);
                    if !p.img(&app.id, b, 1.) {
                        p.fill(b, 10., [1., 1., 1., 0.10]);
                        p.text(&app.name.chars().take(1).collect::<String>(), b, 16., 800, 110, 1, WHITE);
                    }
                    let c = app.wins.len().min(3);
                    let front = app.wins.contains(&self.front);
                    let (w, gap) = if front { (18. / c as f32, 1.5) } else { (4.5, 2.5) };
                    let full = c as f32 * (w + gap) - gap;
                    for d in 0..c {
                        p.fill(r(x - full / 2. + d as f32 * (w + gap), i.b.y + BAR_H - 11.5, w, 4.), 2., if front { p.accent() } else { gfx::a(WHITE, 0.55) });
                    }
                }
                Slot::Chip(n) => self.cfg.chips[n].paint_chip(p, r(x - i.b.w / 2., y - BAR_H / 2., i.b.w, BAR_H), &self.live),
                Slot::Tray => p.icon("<path d='M6.5 14.5L12 9L17.5 14.5'/>", r(x - 10., y - 10., 20., 20.), DIM),
            }
        }
        let l = ((self.label.p - 0.55) / 0.45).clamp(0., 1.);
        if l > 0.01 {
            let b = self.bubble_now(self.label.p.clamp(0., 1.1));
            if self.bubble == Bubble::Label { p.text(&self.label_text, r(b.x + 12., b.y, b.w - 24., b.h), 13.5, 600, 100, 1, a(WHITE, l)); }
            else { p.clip(b, || p.fade(l * ease(self.bub_in), (1. - ease(self.bub_in)) * 8., || self.bubble_paint(p))); }
        }
        let c = ease((self.open.p - 0.62) / 0.38);
        if c > 0.01 {
            // Only as much as the rising liquid already covers.
            let (b, up) = (self.panel(), self.open.p.min(1.));
            p.clip(r(b.x, b.y + b.h * (1. - up) + 6. * (1. - up), b.w, b.h), || p.fade(c, (1. - c) * 26., || self.drawer_paint(p)));
        }
    }
    /// The bubble as it is right now, on its way out of the bar.
    fn bubble_now(&self, l: f32) -> R {
        let (w, h, y) = (mix(16., self.bub.0.p, l), self.bub.1.p * l, self.bar_y());
        let x = self.label_x.p.clamp(w / 2. + 12., self.g.screen.0 - w / 2. - 12.);
        r(x - w / 2., mix(y + 27., y - 33.5, l) - h, w, h)
    }
    fn bubble_paint(&self, p: &Painter) {
        let hot = self.hit(self.mouse.0, self.mouse.1);
        if self.bubble == Bubble::Menu {
            for (i, (act, text)) in self.menu().iter().enumerate() {
                let b = self.row(i);
                if hot == Hit::Menu(i) { p.fill(b, 14., [1., 1., 1., 0.12]); }
                let pinned = self.owner().is_some_and(|i| self.apps[i].pinned);
                let icon = match act {
                    Act::Open => "<path d='M12 5.5V18.5 M5.5 12H18.5'/>",
                    Act::Close => "<path d='M7 7L17 17 M17 7L7 17'/>",
                    Act::Pin if pinned => "<path d='M9 4H15L14.4 10L17.5 13.5H6.5L9.6 10Z M12 13.5V20 M4.5 4.5L19.5 19.5'/>",
                    Act::Pin => "<path d='M9 4H15L14.4 10L17.5 13.5H6.5L9.6 10Z M12 13.5V20'/>",
                };
                p.icon(icon, r(b.x + 12., b.cy() - 8.5, 17., 17.), if hot == Hit::Menu(i) { p.accent() } else { DIM });
                p.text(text, r(b.x + 40., b.y, b.w - 44., b.h), 14., 600, 100, 0, WHITE);
            }
            return;
        }
        let Some(app) = self.owner().map(|i| &self.apps[i]) else { return };
        for (i, (h, t)) in self.thumb_boxes().into_iter().enumerate() {
            let on = hot == Hit::Peek(i) || hot == Hit::PeekClose(i);
            if on { p.fill(r(t.x - 6., t.y - 27., t.w + 12., t.h + 34.), 15., [1., 1., 1., 0.12]); }
            let name = title(h);
            p.text(if name.is_empty() { &app.name } else { &name }, r(t.x + 3., t.y - 25., t.w - 28., 22.), 12.5, 600, 100, 0, if on || h == self.front { WHITE } else { DIM });
            if on { p.icon("<path d='M7 7L17 17 M17 7L7 17'/>", r(t.x + t.w - 18., t.y - 21., 15., 15.), if hot == Hit::PeekClose(i) { p.accent() } else { DIM }); }
            p.fill(t, 6., [1., 1., 1., 0.05]);
            p.img(&app.id, r(t.cx() - 20., t.cy() - 20., 40., 40.), 0.9); // stays visible for a minimised window, which has no picture
        }
    }
    fn drawer_paint(&self, p: &Painter) {
        let b = self.panel();
        let q = r(b.x + 34., b.y + 22., b.w - 68., 44.);
        let blank = self.query.is_empty();
        if blank { p.text("Type to find an app", q, 25., 600, 104, 0, a(DIM, 0.62)); } else { p.text(&self.query, q, 25., 750, 104, 0, WHITE); }
        let caret = q.x + if blank { -5. } else { text_width(&self.g, &self.query, 25., 750, 104) + 3. };
        p.fill(r(caret, q.y + 9., 2.5, 26.), 1.2, p.accent());
        if blank {
            for (i, t) in ALL.into_iter().enumerate() { t.paint_tile(p, self.tile(i), &self.live); }
            p.text("Drag a tool to the desktop, or onto the bar. Right-click one to remove it.", r(b.x + 30., b.y + 170., b.w - 60., 26.), 12.5, 500, 100, 0, a(DIM, 0.8));
        }
        let g = self.grid();
        let hot = self.hit(self.mouse.0, self.mouse.1);
        p.clip(g, || {
            for (n, &e) in self.found.iter().enumerate() {
                let c = self.cell(n);
                if c.y > g.y + g.h || c.y + c.h < g.y { continue; }
                let e = &self.entries[e];
                if hot == Hit::Entry(n) || (n == self.pick && !blank) { p.fill(c.grow(-3.), 18., [1., 1., 1., if hot == Hit::Entry(n) { 0.10 } else { 0.14 }]); }
                let show = ((g.y + g.h - c.y) / 70.).clamp(0., 1.).powi(2); // rows fade out at the bottom edge
                if !p.img(&e.id, r(c.cx() - 18., c.y + 9., 36., 36.), show) { p.fill(r(c.cx() - 16., c.y + 11., 32., 32.), 11., [1., 1., 1., 0.07 * show]); }
                p.text(&e.name, r(c.x + 3., c.y + 49., c.w - 6., 31.), 11.5, 520, 94, 3, a(WHITE, show));
            }
        });
        if self.found.is_empty() && !blank { p.text("No app with that name", r(g.x, g.y + 20., g.w, 40.), 16., 600, 100, 1, DIM); }
        let (rep, start, quit) = self.footer();
        for (b, on, text) in [(rep, self.cfg.replace, "Hide the Windows taskbar"), (start, self.startup, "Start with Windows")] {
            p.fill(r(b.x + 8., b.y + 7., 36., 20.), 10., if on { p.accent() } else { [1., 1., 1., 0.16] });
            p.fill(r(b.x + if on { 27. } else { 11. }, b.y + 10., 14., 14.), 7., if on { INK } else { WHITE });
            p.text(text, r(b.x + 54., b.y, b.w - 54., b.h), 13., 560, 100, 0, WHITE);
        }
        p.text("Quit", quit, 13., 560, 100, 1, DIM);
    }

    // ---- drawing a card ----
    fn card_scene(&self, c: &Card) -> Scene {
        let b = c.body();
        let mut s = Scene { time: self.time, ripples: c.ripples.clone(), agit: c.slosh, bevel: 20., calm: 0.25, opacity: c.size.p.clamp(0., 1.), ..Default::default() };
        if c.tool == Tool::Clock {
            (s.bevel, s.calm, s.gloss, s.morph, s.masks) = (15., 0., 0.42, ease(c.morph), c.masks.clone());
            let w = text_width(&self.g, &self.live.date, 17., 650, 112) + 44.;
            s.add(r(b.cx() - w / 2., b.y + b.h - 41., w, 38.), 19., 14., 0.);
            return s;
        }
        if c.tool == Tool::Music { s.agit += self.live.peak * 0.9; } else { s.level = c.level.p; }
        s.add(b, 40., 34., 0.);
        // The part that trails behind while you drag it.
        let (dx, dy) = (c.off.0.p, c.off.1.p);
        if dx.abs() + dy.abs() > 0.5 { s.add(r(b.x - dx * 0.9 + 12., b.y - dy * 0.9 + 12., b.w - 24., b.h - 24.), 34., 34., 0.); }
        s
    }
    fn card_paint(&self, c: &Card, p: &Painter) {
        let (b, v) = (c.body(), c.view());
        if c.size.p < 0.5 { return; }
        if c.tool.level(&self.live) < 0. { return c.tool.paint_card(p, b, &self.live, false); }
        let line = v.h - 28. - c.level.p * (v.h - 56.);
        p.clip(r(0., 0., v.w, line), || c.tool.paint_card(p, b, &self.live, false));
        p.clip(r(0., line, v.w, v.h), || c.tool.paint_card(p, b, &self.live, true));
    }

    fn render(&mut self) {
        if self.dirty && let Some(mut s) = self.surf.take() {
            let tall = self.open.p > 0.004 || self.open.to > 0.5;
            // Three heights: the bar, the bar with a grown bubble, and everything.
            let strip = if self.label.p > 0.01 && self.bub.1.p.max(self.bub.1.to) > 40. { BAR_H + GAP + THUMB + 130. } else { STRIP };
            let view = if tall { r(0., 0., self.g.screen.0, self.win_h) } else { r(0., self.win_h - strip, self.g.screen.0, strip) };
            let _ = s.resize(&self.g, view);
            let mut sc = self.bar_scene();
            for q in &mut sc.shapes { q.0[1] -= view.y; }
            for q in &mut sc.ripples { q[1] -= view.y; }
            let top = self.g.screen.1 - self.win_h;
            if let Err(e) = s.draw(&self.g, (0., top), &sc, |p| p.shift(-view.y, || self.bar_paint(p))) { log(&format!("draw: {e}")); }
            self.surf = Some(s);
            self.dirty = false;
            self.shape_region();
            self.update_peeks();
        }
        for i in 0..self.cards.len() {
            if !self.cards[i].dirty { continue; }
            if let Some(mut s) = self.cards[i].surf.take() {
                let c = &self.cards[i];
                if let Err(e) = s.draw(&self.g, (c.x, c.y), &self.card_scene(c), |p| self.card_paint(c, p)) { log(&format!("draw card: {e}")); }
                self.cards[i].surf = Some(s);
            }
            self.cards[i].dirty = false;
        }
        self.cards.retain(|c| {
            let gone = c.dying && c.size.p < 0.02;
            if gone { unsafe { let _ = DestroyWindow(c.hwnd); } }
            !gone
        });
    }
    /// The bar window is wider and taller than the bar. This limits it to the liquid, so clicks elsewhere reach the apps below.
    fn shape_region(&mut self) {
        let s = self.g.scale;
        let (l, rr) = self.edges.iter().filter(|e| e.1.to - e.0.to > 2.).fold((1e6f32, 0f32), |m, e| (m.0.min(e.0.to), m.1.max(e.1.to)));
        let shown = self.label.p > 0.01 || self.hover.is_some();
        let b = self.bubble_box();
        // While something shows above the bar: its height, and wide enough for its label to slide along.
        let top = if shown { (b.h + 53.).max(84.) as i32 } else { 12 };
        let side = if shown { 120 } else { 0 };
        let key = ((l as i32 - 24 - side).min(if shown { b.x as i32 - 20 } else { i32::MAX }), (rr as i32 + 24 + side).max(if shown { (b.x + b.w) as i32 + 20 } else { 0 }), top, self.open.p > 0.004 || self.open.to > 0.5);
        if key == self.region || self.hwnd.is_invalid() { return; }
        self.region = key;
        let px = |v: f32| (v * s) as i32;
        unsafe {
            let rgn = CreateRectRgn(px(key.0 as f32), px(self.bar_y() - key.2 as f32), px(key.1 as f32), px(self.win_h));
            if key.3 {
                let p = self.panel().grow(40.);
                let more = CreateRectRgn(px(p.x), px(p.y), px(p.x + p.w), px(self.win_h));
                CombineRgn(Some(rgn), Some(rgn), Some(more), RGN_OR);
                let _ = DeleteObject(more.into());
            }
            SetWindowRgn(self.hwnd, Some(rgn), false);
        }
    }

    // ---- behaviour ----
    fn want_icons(&mut self) {
        let mut ids: Vec<String> = self.apps.iter().map(|a| a.id.clone()).collect();
        if self.open.to > 0.5 {
            let g = self.grid().grow(90.);
            ids.extend(self.found.iter().enumerate().filter(|(n, _)| { let c = self.cell(*n); c.y < g.y + g.h && c.y + c.h > g.y }).map(|(_, e)| self.entries[*e].id.clone()));
        }
        for id in ids {
            if !self.asked.contains(&id) && let Some(ask) = &self.ask { let _ = ask.send(Ask(id.clone(), 64)); self.asked.insert(id); }
        }
    }
    fn search(&mut self) {
        let used = |e: &Entry| self.cfg.used.get(&e.id).copied().unwrap_or(0) as i32;
        let mut f: Vec<(i32, usize)> = self.entries.iter().enumerate().filter_map(|(i, e)| {
            if self.query.trim().is_empty() { Some((used(e), i)) } else { fuzzy(&self.query, &e.name).map(|s| (s + used(e).min(12), i)) }
        }).collect();
        f.sort_by_key(|(s, i)| (-s, *i));
        self.found = f.into_iter().map(|x| x.1).collect();
        self.pick = 0;
        self.scroll = Spring::default();
        self.want_icons();
        self.dirty = true;
    }
    fn set_open(&mut self, on: bool) {
        if on == (self.open.to > 0.5) { return; }
        self.open.to = on as u8 as f32;
        self.hide_bubble();
        self.dirty = true;
        if on {
            self.query.clear();
            self.startup = autostart();
            self.search();
            let x = self.anims.get("start").map_or(0., |a| a.x.p);
            self.ripples.push([x, self.bar_y() + 28., 0., 0.9]);
            unsafe { let _ = SetForegroundWindow(self.hwnd); let _ = SetFocus(Some(self.hwnd)); }
        }
    }
    fn run_entry(&mut self, n: usize) {
        let Some(e) = self.found.get(n).map(|i| self.entries[*i].clone()) else { return };
        *self.cfg.used.entry(e.id.clone()).or_default() += 1;
        self.cfg.save();
        launch(&if e.id.contains(r":\") { e.id } else { format!(r"shell:AppsFolder\{}", e.id) });
        self.set_open(false);
    }
    fn set_replace(&mut self, on: bool) {
        if on {
            if !self.guarded { return log("no guard running, so the Windows taskbar stays"); }
            self.before = work_area();
            hide_native(self.whole());
        } else { show_native(Some(self.before)); }
        self.cfg.replace = on;
        self.cfg.save();
        self.dirty = true;
    }
    fn use_tool(&mut self, t: Tool) {
        match t {
            Tool::Volume => { self.sys.set_mute(!self.live.muted); self.sys.read_volume(&mut self.live); }
            Tool::Music => press(VK_MEDIA_PLAY_PAUSE),
            Tool::Timer => { if self.live.timer_left <= 0. { self.live.timer_left = self.live.timer_total; } self.live.timer_on = !self.live.timer_on; }
            Tool::Clock => launch("ms-clock:"),
            Tool::Battery => launch("ms-settings:batterysaver"),
            Tool::Load => launch("taskmgr.exe"),
        }
        self.touch_all();
    }
    fn scroll_tool(&mut self, t: Tool, d: f32) {
        match t {
            Tool::Volume => { self.sys.set_volume(self.live.volume + d * 0.04); self.sys.read_volume(&mut self.live); }
            Tool::Timer if !self.live.timer_on => {
                self.cfg.minutes = (self.cfg.minutes as f32 + d).clamp(1., 180.) as u32;
                self.live.timer_total = self.cfg.minutes as f32 * 60.;
                self.live.timer_left = self.live.timer_total;
                self.cfg.save();
            }
            _ => return,
        }
        self.touch_all();
    }
    fn touch_all(&mut self) { self.dirty = true; for c in &mut self.cards { c.dirty = true; } }

    fn tick(&mut self) {
        self.sys.read(&mut self.live);
        if self.live.timer_on {
            self.live.timer_left = (self.live.timer_left - 1.).max(0.);
            if self.live.timer_left <= 0. {
                self.live.timer_on = false;
                self.quake = 1.;
                for c in &mut self.cards { c.slosh = 1.; }
                unsafe { let _ = MessageBeep(MB_ICONASTERISK); }
            }
        }
        let now = self.cfg.chips.iter().map(|t| t.value(&self.live)).collect::<Vec<_>>().join("|");
        if now != self.seen || self.open.to > 0.5 { self.seen = now; self.dirty = true; }
        for c in self.cards.iter_mut().filter(|c| c.tool != Tool::Clock) {
            let v = c.tool.value(&self.live);
            if c.shown != v { c.shown = v; c.dirty = true; }
        }
        if self.cfg.replace {
            // Windows sometimes puts its taskbar back (the Win key does). Hide it again once the pointer has left it.
            self.peek = (self.peek - 1.).max(0.);
            let pt = cursor();
            let over = native_bars().iter().any(|h| unsafe {
                let mut q = RECT::default();
                IsWindowVisible(*h).as_bool() && GetWindowRect(*h, &mut q).is_ok() && PtInRect(&q, pt).as_bool()
            });
            if self.peek <= 0. && !over { hide_native(self.whole()); }
        }
    }
    /// The screen above our own strip: what other windows may use once the Windows taskbar is gone.
    fn whole(&self) -> RECT {
        let s = self.g.scale;
        RECT { left: 0, top: 0, right: (self.g.screen.0 * s).round() as i32, bottom: (self.g.screen.1 * s).round() as i32 - strip(s) }
    }
    fn trace_places(&self) { if std::env::var_os("PUDDLE_TRACE").is_some() { for i in self.layout().0 { trace(&format!("at {:.0} {}", i.b.cx(), i.key)); } } }
    fn refresh_apps(&mut self) {
        let t = Instant::now();
        let front = unsafe { GetForegroundWindow() }.0 as isize;
        let now = apps(&self.apps, &self.pins);
        if now != self.apps || front != self.front {
            let mine = |s: &Self, l: &[AppSlot]| s.owner().and_then(|i| s.apps.get(i)).and_then(|o| l.iter().find(|a| a.id == o.id)).map(|a| a.wins.len());
            let (had, has) = (mine(self, &self.apps), mine(self, &now));
            (self.apps, self.front, self.dirty) = (now, front, true);
            self.trace_places();
            // A window opened or closed while its previews are up.
            if self.bubble != Bubble::Label && had != has { if has.unwrap_or(0) > 0 { self.show_bubble(self.bubble) } else { self.hide_bubble() } }
            self.want_icons();
        }
        self.settle_cards();
        self.scans.0 += 1;
        self.scans.1 += t.elapsed().as_secs_f32();
    }
    fn click_slot(&mut self, s: Slot) {
        if self.bubble != Bubble::Label { self.show_bubble(Bubble::Label); }
        let key = self.layout().0.into_iter().find(|i| i.slot == s).map(|i| i.key).unwrap_or_default();
        if let Some(a) = self.anims.get_mut(&key) {
            a.hop.v = 150.;
            self.ripples.push([a.x.p, self.win_h - GAP - BAR_H / 2., 0., 0.8]);
        }
        match s {
            Slot::Start => self.set_open(self.open.to < 0.5),
            Slot::App(i) => {
                let a = self.apps[i].clone();
                if a.wins.is_empty() { launch(&a.open); }
                else if !a.wins.contains(&self.front) { focus(a.wins[0]); }
                else if a.wins.len() == 1 { unsafe { let _ = ShowWindowAsync(HWND(self.front as *mut _), SW_MINIMIZE); } }
                else { focus(a.wins[a.wins.len() - 1]); } // next window of the same app
            }
            Slot::Chip(i) => self.use_tool(self.cfg.chips[i]),
            Slot::Tray => {
                show_native(None);
                self.peek = 6.;
            }
        }
    }

    // ---- cards ----
    fn add_card(&mut self, tool: Tool, x: f32, y: f32, float: bool) -> usize {
        let mut c = Card {
            tool, hwnd: HWND::default(), surf: None, x, y, float, off: Default::default(), size: Spring { p: 0.35, v: 0., to: 1. }, level: Spring::default(), slosh: 0.6,
            press: None, grab: None, masks: None, shown: String::new(), morph: 1., ripples: vec![], dirty: true, dying: false,
        };
        if !self.hwnd.is_invalid() {
            let (s, v) = (self.g.scale, c.view());
            c.hwnd = make_window(w!("PuddleCard"), (x * s) as i32, (y * s) as i32, (v.w * s) as i32, (v.h * s) as i32, false);
            c.surf = Surface::new(&self.g, c.hwnd, v).map_err(|e| log(&format!("card: {e}"))).ok();
            unsafe {
                // The clear margin shouldn't swallow clicks.
                SetWindowRgn(c.hwnd, Some(CreateRectRgn((12. * s) as i32, (12. * s) as i32, ((v.w - 12.) * s) as i32, ((v.h - 6.) * s) as i32)), false);
                let _ = ShowWindow(c.hwnd, SW_SHOWNA);
            }
        }
        self.cards.push(c);
        self.cards.len() - 1
    }
    /// Floating cards stay above windows; the rest stay on the desktop.
    fn settle_cards(&self) {
        for c in self.cards.iter().filter(|c| c.grab.is_none() && !c.hwnd.is_invalid()) { place(c.hwnd, c.float); }
    }
    fn tear_off(&mut self, tool: Tool, chip: Option<usize>) {
        if let Some(i) = chip { self.cfg.chips.remove(i); self.hover = None; }
        self.set_open(false);
        let pt = cursor();
        let (s, (w, h)) = (self.g.scale, tool.card());
        let i = self.add_card(tool, pt.x as f32 / s - w / 2. - M, pt.y as f32 / s - h / 2. - M, true);
        let c = &mut self.cards[i];
        (c.grab, c.press) = (Some((w / 2. + M, h / 2. + M)), Some((pt.x, pt.y)));
        place(c.hwnd, true);
        unsafe { SetCapture(c.hwnd); }
    }
    fn over_bar(&self, x: f32, y: f32) -> bool {
        y > self.g.screen.1 - BAR_H - 40. && x > self.edges[0].0.p - 40. && x < self.edges.iter().fold(0f32, |m, e| m.max(e.1.p)) + 80.
    }
    fn drag_card(&mut self, i: usize) {
        let (pt, s) = (cursor(), self.g.scale);
        let c = &mut self.cards[i];
        let Some((px, py)) = c.press else { return };
        if c.grab.is_none() && (pt.x - px).abs() + (pt.y - py).abs() > 7 {
            c.grab = Some((px as f32 / s - c.x, py as f32 / s - c.y));
            place(c.hwnd, true);
        }
        let Some((gx, gy)) = c.grab else { return };
        let (x, y) = (pt.x as f32 / s - gx, pt.y as f32 / s - gy);
        c.carry(x, y);
        unsafe { let _ = SetWindowPos(c.hwnd, None, (x * s) as i32, (y * s) as i32, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE); }
    }
    fn drop_card(&mut self, i: usize) {
        unsafe { let _ = ReleaseCapture(); }
        let (pt, s) = (cursor(), self.g.scale);
        let (cx, cy) = (pt.x as f32 / s, pt.y as f32 / s);
        let was_drag = self.cards[i].grab.take().is_some();
        if self.cards[i].press.take().is_none() { return; }
        let tool = self.cards[i].tool;
        if !was_drag {
            let c = &mut self.cards[i];
            let (x, y) = (cx - c.x, cy - c.y);
            c.ripples.push([x, y, 0., 1.]);
            c.slosh = (c.slosh + 0.35).min(1.);
            if tool != Tool::Music { return self.use_tool(tool); }
            let b = c.body();
            for (n, k) in [VK_MEDIA_PREV_TRACK, VK_MEDIA_PLAY_PAUSE, VK_MEDIA_NEXT_TRACK].into_iter().enumerate() {
                if music_button(b, n).grow(5.).has(x, y) { press(k); }
            }
            return;
        }
        if self.over_bar(cx, cy) {
            if !self.cfg.chips.contains(&tool) { self.cfg.chips.push(tool); }
            self.cards[i].dying = true;
            self.cards[i].size.to = 0.;
            self.ripples.push([cx, self.bar_y() + 28., 0., 1.2]);
            self.quake = 0.35;
        } else {
            let c = &mut self.cards[i];
            c.float = over_window(pt.x, pt.y);
            c.ripples.push([c.view().cx(), c.view().cy(), 0., 0.8]);
        }
        self.settle_cards();
        self.save_cards();
        self.dirty = true;
    }
    fn save_cards(&mut self) {
        self.cfg.cards = self.cards.iter().filter(|c| !c.dying).map(|c| (c.tool, c.x, c.y, c.float)).collect();
        self.cfg.save();
    }

    fn frame(&mut self) -> Pace {
        let since = self.last.elapsed().as_secs_f32();
        // Any stray message wakes us. With only music playing, that must not add frames.
        if self.pace == Pace::Slow && since < BEAT && !self.dirty && self.cards.iter().all(|c| !c.dirty) { return Pace::Slow; }
        self.last = Instant::now();
        let p = self.step(since.min(0.05));
        self.pace = p;
        let t = Instant::now();
        self.render();
        if p == Pace::Slow { self.slow.0 += 1; self.slow.1 += self.last.elapsed().as_secs_f32(); }
        if p == Pace::Full { self.spent[0] += 1.; self.spent[1] += (t - self.last).as_secs_f32(); self.spent[2] += t.elapsed().as_secs_f32(); }
        p
    }
}

/// Pinned and running apps, read on a thread of its own at startup.
fn list_apps(own: Option<Vec<AppSlot>>) -> (Vec<AppSlot>, Vec<AppSlot>) {
    unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
    let p = own.unwrap_or_else(pins);
    let a = apps(&[], &p);
    (p, a)
}
/// Pixels reserved at the bottom of the screen.
fn strip(scale: f32) -> i32 { ((BAR_H + GAP * 2.) * scale) as i32 }
fn cursor() -> POINT { let mut p = POINT::default(); unsafe { let _ = GetCursorPos(&mut p); } p }

/// Put a card on the desktop layer, or above everything if it floats.
fn place(h: HWND, float: bool) {
    let put = |after: HWND| unsafe { let _ = SetWindowPos(h, Some(after), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); };
    if float { return put(HWND_TOPMOST); }
    put(HWND_BOTTOM);
    // Show Desktop lifts the desktop over every window, cards included. If it is above us now, climb back over it.
    let all = all_windows();
    let (me, desk) = (all.iter().position(|w| *w == h), all.iter().position(|w| is_desktop(*w)));
    if let (Some(m), Some(d)) = (me, desk) && d < m { put(if d == 0 { HWND_TOP } else { all[d - 1] }); }
}

fn make_window(class: PCWSTR, x: i32, y: i32, w: i32, h: i32, top: bool) -> HWND {
    let ex = WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | if top { WS_EX_TOPMOST } else { WINDOW_EX_STYLE(0) };
    unsafe { CreateWindowExW(ex, class, w!("puddle"), WS_POPUP, x, y, w, h, None, None, Some(GetModuleHandleW(None).unwrap_or_default().into()), None).unwrap_or_default() }
}

unsafe extern "system" fn on_window_event(_: HWINEVENTHOOK, ev: u32, _: HWND, obj: i32, _: i32, _: u32, _: u32) {
    if obj == 0 || ev == EVENT_SYSTEM_FOREGROUND {
        unsafe { if let Ok(b) = FindWindowW(w!("PuddleBar"), None) { let _ = PostMessageW(Some(b), WM_WINDOWS, WPARAM(0), LPARAM(0)); } }
    }
}

unsafe extern "system" fn wndproc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let done = APP.with(|a| {
        // Windows calls back into us while we are already busy (moving a window, say). Those calls can take the default path.
        let Ok(mut a) = a.try_borrow_mut() else { return None };
        let a = a.as_mut()?;
        if h == a.hwnd { return on_bar(a, msg, wp, lp); }
        let i = a.cards.iter().position(|c| c.hwnd == h)?;
        on_card(a, i, msg, wp)
    });
    done.unwrap_or_else(|| unsafe { DefWindowProcW(h, msg, wp, lp) })
}
fn xy(lp: LPARAM, s: f32) -> (f32, f32) { ((lp.0 & 0xffff) as i16 as f32 / s, ((lp.0 >> 16) & 0xffff) as i16 as f32 / s) }
fn wheel(wp: WPARAM) -> f32 { ((wp.0 >> 16) & 0xffff) as i16 as f32 / 120. }

fn on_bar(a: &mut App, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let ok = Some(LRESULT(0));
    match msg {
        WM_MOUSEMOVE => {
            a.mouse = xy(lp, a.g.scale);
            // With PUDDLE_TEST set there may be no real pointer here, and asking about it would end the hover at once.
            if !a.tracking && std::env::var_os("PUDDLE_TEST").is_none() {
                a.tracking = true;
                unsafe { let _ = TrackMouseEvent(&mut TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: a.hwnd, dwHoverTime: 0 }); }
            }
            if let Some((hit, x, y)) = a.press && (a.mouse.0 - x).abs() + (a.mouse.1 - y).abs() > 7. {
                match hit {
                    Hit::Tile(t) => { a.press = None; a.tear_off(t, None); return ok; }
                    Hit::Slot(Slot::Chip(i)) if y - a.mouse.1 > 12. => { a.press = None; let t = a.cfg.chips[i]; a.tear_off(t, Some(i)); return ok; }
                    _ => {}
                }
            }
            let hit = a.hit(a.mouse.0, a.mouse.1);
            if a.bubble != Bubble::Label { a.dirty = true; }
            if matches!(hit, Hit::Bubble | Hit::Peek(_) | Hit::PeekClose(_) | Hit::Menu(_)) { return ok; }
            let item = match hit { Hit::Slot(s) => a.layout().0.into_iter().find(|i| i.slot == s), _ => None };
            let key = item.as_ref().map(|i| i.key.clone());
            if key != a.hover {
                let peeking = a.hover.is_some() && a.bubble == Bubble::Peek;
                a.hover = key;
                a.dirty = true;
                unsafe { let _ = KillTimer(Some(a.hwnd), 3); }
                if let Some(i) = &item {
                    a.label_text = match i.slot {
                        Slot::Start => "Everything".into(),
                        Slot::App(n) => a.apps[n].wins.first().map(|w| title(*w)).filter(|t| !t.is_empty()).unwrap_or(a.apps[n].name.clone()),
                        Slot::Chip(n) => match a.cfg.chips[n] {
                            Tool::Clock => a.live.date.clone(),
                            Tool::Music if !a.live.artist.is_empty() => a.live.artist.clone(),
                            t => t.name().into(),
                        },
                        Slot::Tray => "Windows taskbar and tray".into(),
                    };
                    a.label_x.to = i.b.cx();
                    if a.label.p < 0.05 { a.label_x = Spring::at(i.b.cx()); }
                    let running = matches!(i.slot, Slot::App(n) if !a.apps[n].wins.is_empty());
                    a.show_bubble(if peeking && running { Bubble::Peek } else { Bubble::Label });
                    if running && !peeking { unsafe { SetTimer(Some(a.hwnd), 3, 420, None); } } // rest on an app and its label grows into previews
                }
            }
            if a.open.to > 0.5 { a.dirty = true; }
            ok
        }
        WM_MOUSELEAVE => { (a.tracking, a.mouse) = (false, (-1., -1.)); a.hide_bubble(); ok }
        WM_LBUTTONDOWN => { let (x, y) = xy(lp, a.g.scale); a.press = Some((a.hit(x, y), x, y)); unsafe { SetCapture(a.hwnd); } ok }
        WM_LBUTTONUP => {
            unsafe { let _ = ReleaseCapture(); }
            let (x, y) = xy(lp, a.g.scale);
            let hit = a.hit(x, y);
            let Some((down, ..)) = a.press.take() else { return ok };
            trace(&format!("click at {x:.0},{y:.0}: {down:?} then {hit:?}"));
            if down != hit { return ok; }
            match hit {
                Hit::Slot(s) => a.click_slot(s),
                Hit::Tile(t) => { a.ripples.push([x, y, 0., 0.5]); a.use_tool(t) }
                Hit::Entry(n) => a.run_entry(n),
                Hit::Replace => a.set_replace(!a.cfg.replace),
                Hit::Startup => { set_autostart(!a.startup); a.startup = autostart(); a.dirty = true; }
                Hit::Menu(i) => { let act = a.menu()[i].0; a.run_act(act) }
                Hit::Peek(i) => { let h = a.thumbs[i].0; a.hide_bubble(); focus(h) }
                Hit::PeekClose(i) => close(a.thumbs[i].0),
                Hit::Bubble => {}
                Hit::Quit => unsafe { PostQuitMessage(0) },
                Hit::Body => a.ripples.push([x, y, 0., 0.5]),
                Hit::None => {}
            }
            ok
        }
        WM_MBUTTONUP => { let (x, y) = xy(lp, a.g.scale); if let Hit::Slot(Slot::App(i)) = a.hit(x, y) { launch(&a.apps[i].open); } ok }
        WM_RBUTTONUP => {
            let (x, y) = xy(lp, a.g.scale);
            match a.hit(x, y) {
                Hit::Slot(Slot::Chip(i)) => { a.cfg.chips.remove(i); a.cfg.save(); a.hide_bubble(); }
                Hit::Slot(s @ Slot::App(_)) => {
                    unsafe { let _ = KillTimer(Some(a.hwnd), 3); }
                    if let Some(i) = a.layout().0.into_iter().find(|i| i.slot == s) {
                        a.label_x.to = i.b.cx();
                        if a.label.p < 0.05 { a.label_x = Spring::at(i.b.cx()); }
                        trace(&format!("menu for {}", i.key));
                        a.hover = Some(i.key);
                        a.show_bubble(Bubble::Menu);
                    }
                }
                _ => {}
            }
            ok
        }
        WM_MOUSEWHEEL => {
            let d = wheel(wp);
            match a.hit(a.mouse.0, a.mouse.1) {
                Hit::Slot(Slot::Chip(i)) => a.scroll_tool(a.cfg.chips[i], d),
                Hit::Tile(t @ (Tool::Volume | Tool::Timer)) => a.scroll_tool(t, d),
                _ if a.open.to > 0.5 => {
                    let rows = a.found.len().div_ceil(8) as f32 * 88.;
                    a.scroll.to = (a.scroll.to - d * 132.).clamp(0., (rows - a.grid().h).max(0.));
                    a.dirty = true;
                }
                _ => {}
            }
            ok
        }
        WM_CHAR if a.open.to > 0.5 => {
            match char::from_u32(wp.0 as u32) {
                Some('\u{8}') => { a.query.pop(); }
                Some(c) if !c.is_control() && a.query.len() < 60 => a.query.push(c),
                _ => return ok,
            }
            a.search();
            ok
        }
        WM_KEYDOWN if a.open.to > 0.5 => {
            let last = a.found.len().saturating_sub(1);
            match VIRTUAL_KEY(wp.0 as u16) {
                VK_ESCAPE => if a.query.is_empty() { a.set_open(false) } else { a.query.clear(); a.search() },
                VK_RETURN => a.run_entry(a.pick),
                VK_RIGHT => a.pick = (a.pick + 1).min(last),
                VK_LEFT => a.pick = a.pick.saturating_sub(1),
                VK_DOWN => a.pick = (a.pick + 8).min(last),
                VK_UP => a.pick = a.pick.saturating_sub(8),
                _ => return None,
            }
            let (c, g) = (a.cell(a.pick), a.grid());
            if c.y + c.h > g.y + g.h { a.scroll.to += c.y + c.h - g.y - g.h; } else if c.y < g.y { a.scroll.to = (a.scroll.to + c.y - g.y).max(0.); }
            a.dirty = true;
            ok
        }
        WM_ACTIVATE => {
            if wp.0 & 0xffff == 0 && a.open.to > 0.5 { trace(&format!("drawer closed, focus went to a {:?} window", class(HWND(lp.0 as *mut _)))); a.set_open(false); }
            ok
        }
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        WM_HOTKEY => { a.set_open(a.open.to < 0.5); ok }
        WM_TIMER => {
            if wp.0 != 1 { unsafe { let _ = KillTimer(Some(a.hwnd), wp.0); } }
            match wp.0 {
                1 => a.tick(),
                2 => a.refresh_apps(),
                _ => if a.bubble == Bubble::Label && a.press.is_none() && a.open.to < 0.5 && a.owner().is_some_and(|i| !a.apps[i].wins.is_empty()) {
                    trace(&format!("peek for {}", a.hover.as_deref().unwrap_or_default()));
                    a.show_bubble(Bubble::Peek);
                },
            }
            ok
        }
        WM_WINDOWS => { unsafe { SetTimer(Some(a.hwnd), 2, 60, None); } ok }
        WM_NEWS => {
            let news: Vec<News> = a.news.iter().flat_map(|n| n.try_iter()).collect();
            for n in news {
                match n {
                    News::Icon(id, px, w, h) => a.g.image(&id, &px, w, h),
                    News::Apps(e) => { trace("app list"); a.entries = e; a.search(); }
                    News::Song { title, artist, playing } => { (a.live.title, a.live.artist, a.live.playing) = (title, artist, playing); a.touch_all(); }
                }
            }
            a.want_icons();
            a.dirty = true;
            ok
        }
        WM_BAR => {
            if wp.0 as u32 == windows::Win32::UI::Shell::ABN_FULLSCREENAPP {
                unsafe { let _ = SetWindowPos(a.hwnd, Some(if lp.0 != 0 { HWND_BOTTOM } else { HWND_TOPMOST }), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE); }
            }
            ok
        }
        WM_SETTINGCHANGE if wp.0 as u32 == SPI_SETDESKWALLPAPER.0 => { a.g.reload_wall(); a.touch_all(); ok }
        // ponytail: a new resolution or scale restarts the app instead of rebuilding every surface in place.
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            if let Ok(me) = std::env::current_exe() { let _ = std::process::Command::new(me).arg("--again").spawn(); }
            unsafe { PostQuitMessage(0) };
            ok
        }
        WM_CLOSE | WM_ENDSESSION => { unsafe { PostQuitMessage(0) }; ok }
        _ => None,
    }
}
fn on_card(a: &mut App, i: usize, msg: u32, wp: WPARAM) -> Option<LRESULT> {
    match msg {
        WM_LBUTTONDOWN => { let p = cursor(); a.cards[i].press = Some((p.x, p.y)); unsafe { SetCapture(a.cards[i].hwnd); } }
        WM_MOUSEMOVE => a.drag_card(i),
        WM_LBUTTONUP => a.drop_card(i),
        WM_RBUTTONUP => { let c = &mut a.cards[i]; (c.dying, c.size.to, c.dirty) = (true, 0., true); a.save_cards(); }
        WM_MOUSEWHEEL => { let t = a.cards[i].tool; a.cards[i].slosh = 0.5; a.scroll_tool(t, wheel(wp)); }
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
        _ => return None,
    }
    Some(LRESULT(0))
}

fn main() {
    trace("start");
    std::panic::set_hook(Box::new(|p| log(&format!("crashed: {p}"))));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let num = |i: usize| args.get(i).and_then(|s| s.parse::<isize>().ok()).unwrap_or(0);
    match args.first().map(|s| s.as_str()) {
        Some("--guard") => return guard(num(1) as u32, num(2)),
        Some("--restore") => return guard(0, 0),
        Some("--quit") => unsafe {
            if let Ok(h) = FindWindowW(w!("PuddleBar"), None) { let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0)); }
            return;
        },
        _ => {}
    }
    if let Err(e) = run(&args) { log(&format!("stopped: {e}")); }
}

fn run(args: &[String]) -> Result<()> {
    let arg = args.first().map_or("", |s| s);
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        // ponytail: primary monitor only; a second screen would need a bar window of its own.
        let px = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let scale = GetDpiForSystem() as f32 / 96.;
        let dir = args.get(1).map_or("shots", |s| s);
        if arg == "--shots" { return shots(Gfx::new((px.0 as u32, px.1 as u32), scale)?, dir, px); }
        if arg == "--film" { return film(Gfx::new((px.0 as u32, px.1 as u32), scale)?, dir, px); }

        let only = CreateMutexW(None, true, w!("puddle-one"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if arg != "--again" {
                if let Ok(h) = FindWindowW(w!("PuddleBar"), None) { let _ = PostMessageW(Some(h), WM_HOTKEY, WPARAM(1), LPARAM(0)); }
                return Ok(());
            }
            WaitForSingleObject(only, 5000);
        }
        let screen = (px.0 as f32 / scale, px.1 as f32 / scale);
        let mut cfg = std::fs::read_to_string(home().join("puddle.txt")).map(|s| Config::parse(&s)).unwrap_or_else(|_| Config::first_run(screen));
        let own = cfg.pins.clone();
        let listed = std::thread::spawn(move || list_apps(own));
        let g = Gfx::new((px.0 as u32, px.1 as u32), scale)?;
        trace("graphics ready");
        let (replace, cards) = (std::mem::take(&mut cfg.replace), cfg.cards.clone());
        let mut a = App::new(g, cfg, listed.join().unwrap_or_default());
        trace("apps and readings");

        let inst = GetModuleHandleW(None)?;
        for class in [w!("PuddleBar"), w!("PuddleCard"), w!("PuddlePeek")] {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(wndproc), hInstance: inst.into(), lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, ..Default::default() });
        }
        let top = px.1 - (a.win_h * scale).round() as i32;
        a.hwnd = make_window(w!("PuddleBar"), 0, top, px.0, px.1 - top, true);
        a.surf = Some(Surface::new(&a.g, a.hwnd, r(0., a.win_h - STRIP, a.g.screen.0, STRIP))?);
        let hwnd = a.hwnd;
        let (ask, news) = worker(hwnd.0 as isize, WM_NEWS);
        (a.ask, a.news) = (Some(ask), Some(news));
        // Started before we touch anything of Windows' own, so it can always be put back.
        let guard = std::env::current_exe().map_err(|e| e.to_string()).and_then(|me| {
            std::process::Command::new(me).args(["--guard", &std::process::id().to_string(), &(hwnd.0 as isize).to_string()]).spawn().map_err(|e| e.to_string())
        });
        if let Err(e) = &guard { log(&format!("guard did not start: {e}")); }
        a.guarded = guard.is_ok();
        a.want_icons();
        for (t, x, y, f) in cards { a.add_card(t, x, y, f); }
        a.settle_cards();
        a.frame();
        APP.with(|s| *s.borrow_mut() = Some(a));

        let _ = ShowWindow(hwnd, SW_SHOWNA);
        trace("bar on screen");
        if guard.is_ok() { reserve(hwnd, WM_BAR, strip(scale), px); }
        if RegisterHotKey(Some(hwnd), 1, MOD_ALT | MOD_NOREPEAT, VK_SPACE.0 as u32).is_err() { log("Alt+Space is taken by another app; use the first drop on the bar"); }
        SetTimer(Some(hwnd), 1, 1000, None);
        for (lo, hi) in [(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND), (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE)] {
            SetWinEventHook(lo, hi, None, Some(on_window_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
        }
        let app = |f: &mut dyn FnMut(&mut App)| APP.with(|s| if let Some(a) = s.borrow_mut().as_mut() { f(a) });
        trace("strip, hotkey and hooks");
        if replace { app(&mut |a| a.set_replace(true)); }

        app(&mut |a| a.trace_places());
        trace("running");
        let mut msg = MSG::default();
        'run: loop {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT { break 'run; }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let mut pace = Pace::Still;
            app(&mut |a| pace = a.frame());
            match pace {
                Pace::Full => {
                    let t = Instant::now();
                    if DwmFlush().is_err() { std::thread::sleep(std::time::Duration::from_millis(8)) }
                    app(&mut |a| a.spent[3] += t.elapsed().as_secs_f32());
                }
                Pace::Slow => {
                    let mut left = 1;
                    app(&mut |a| left = ((BEAT - a.last.elapsed().as_secs_f32()) * 1e3).max(1.) as u32);
                    MsgWaitForMultipleObjects(None, false, left, QS_ALLINPUT);
                }
                Pace::Still => { let _ = WaitMessage(); app(&mut |a| a.last = Instant::now()); }
            }
        }
        app(&mut |a| { let [n, m, d, w] = a.spent; trace(&format!("{n} moving frames, each: motion {:.2} ms, drawing {:.2} ms, waiting {:.2} ms", m / n * 1e3, d / n * 1e3, w / n * 1e3)); });
        app(&mut |a| trace(&format!("{} music frames took {:.0} ms in all, {} window scans took {:.0} ms", a.slow.0, a.slow.1 * 1e3, a.scans.0, a.scans.1 * 1e3)));
        trace("quitting");
        app(&mut |a| if a.cfg.replace { show_native(Some(a.before)); });
        trace("Windows taskbar back");
        unreserve(hwnd);
        trace("strip freed");
        // Everything is saved and handed back. A normal exit then hangs for many seconds while the graphics driver
        // and system libraries unload, so end here.
        let _ = TerminateProcess(GetCurrentProcess(), 0);
        Ok(())
    }
}

/// The pictures for the docs show these, never what is really installed or open on this PC.
const DEMO: &str = "|Calculator|Calendar|Camera|Character Map|Clock|Command Prompt|Control Panel|Disk Cleanup|Event Viewer|File Explorer|Firefox|Google Chrome|Magnifier|Media Player|Microsoft Edge|Microsoft Store|Narrator|Notepad|On-Screen Keyboard|Outlook|Paint|Phone Link|Photos|Quick Assist|Registry Editor|Settings|Snipping Tool|Sound Recorder|Spotify|Sticky Notes|Task Manager|Terminal|Visual Studio Code|Weather|Windows Security|Xbox|";
const DEMO_BAR: [&str; 7] = ["File Explorer", "Microsoft Edge", "Visual Studio Code", "Terminal", "Spotify", "Photos", "Paint"];

fn sample_window(p: &Painter, t: R, kind: usize) {
    let (bg, bar) = if kind == 0 { ([0.10, 0.11, 0.16, 1.], [0.15, 0.16, 0.22, 1.]) } else { ([0.96, 0.95, 0.93, 1.], [0.88, 0.87, 0.85, 1.]) };
    p.fill(t, 6., bg);
    p.fill(r(t.x, t.y, t.w, 13.), 6., bar);
    let inks: [Col; 4] = [[0.55, 0.70, 1., 0.9], [0.95, 0.62, 0.75, 0.9], [0.60, 0.88, 0.72, 0.9], [0.70, 0.72, 0.82, 0.55]];
    for i in 0..8 {
        let (inset, w) = ([0., 10., 20., 20., 10., 0., 10., 20.][i], [0.52, 0.38, 0.60, 0.30, 0.45, 0.22, 0.56, 0.34][i] * t.w);
        p.fill(r(t.x + 14. + if kind == 0 { inset } else { 0. }, t.y + 22. + i as f32 * 12., w, 4.5), 2.2, if kind == 0 { inks[i % 4] } else { [0.25, 0.25, 0.30, if i == 0 { 0.85 } else { 0.35 }] });
    }
}

struct Studio { a: App, t: Target, dir: String, n: u32 }
impl Studio {
    fn new(g: Gfx, dir: &str, px: (i32, i32)) -> Result<Studio> {
        let _ = std::fs::create_dir_all(dir);
        let mut cfg = Config::first_run(g.screen);
        cfg.cards.clear();
        let mut entries = installed();
        entries.retain(|e| DEMO.contains(&format!("|{}|", e.name)));
        for e in &entries { if let Some((p, w, h)) = icon(&e.id, 64) { g.image(&e.id, &p, w, h); } }
        let apps: Vec<AppSlot> = DEMO_BAR.iter().filter_map(|n| entries.iter().find(|e| e.name == *n)).enumerate()
            .map(|(i, e)| AppSlot { id: e.id.clone(), name: e.name.clone(), open: String::new(), pinned: true, wins: [vec![], vec![1], vec![2, 3], vec![], vec![4], vec![], vec![]][i].clone() }).collect();
        let t = g.texture(px.0 as u32, px.1 as u32, windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM)?;
        let mut a = App::new(g, cfg, (vec![], apps));
        (a.front, a.entries) = (2, entries);
        a.live = Live { time: "19:42".into(), date: "Sunday 20 December".into(), volume: 0.62, battery: 0.81, ram: 0.47, cpu: 0.18, title: "Midnight City".into(), artist: "M83".into(), timer_total: 1500., timer_left: 1044., ..Default::default() };
        a.search();
        Ok(Studio { a, t, dir: dir.into(), n: 0 })
    }
    fn run(&mut self, secs: f32) { for _ in 0..(secs * 120.).round() as u32 { self.a.step(1. / 120.); } }
    fn save(&self, name: &str, pointer: Option<(f32, f32)>) -> Result<()> {
        let a = &self.a;
        a.g.paint_wall(&self.t)?;
        for c in &a.cards { let v = c.view(); a.g.draw(&self.t, false, r(c.x, c.y, v.w, v.h), (c.x, c.y), &a.card_scene(c), |p| a.card_paint(c, p))?; }
        let top = a.g.screen.1 - a.win_h;
        a.g.draw(&self.t, false, r(0., top, a.g.screen.0, a.win_h), (0., top), &a.bar_scene(), |p| {
            a.bar_paint(p);
            // Live previews only exist on a real desktop, so the pictures get two drawn sample windows.
            if a.bubble == Bubble::Peek { for (i, (_, t)) in a.thumb_boxes().into_iter().enumerate() { sample_window(p, t, i); } }
            if let Some((x, y)) = pointer { p.icon("<path fill='#ffffff' stroke='#10121c' stroke-opacity='1' stroke-width='1.4' d='M4 2.5L4 19L8.4 15.2L11.3 21.6L14.2 20.3L11.4 14.1L17 13.6Z'/>", r(x - 5., y - top - 3., 27., 27.), WHITE); }
        })?;
        a.g.save(&self.t, &format!("{}/{name}.png", self.dir))
    }
    fn hover(&mut self, n: Option<usize>) {
        let it = n.and_then(|n| self.a.layout().0.into_iter().nth(n));
        let Some(i) = it else { self.a.hover = None; return };
        if self.a.hover.as_ref() == Some(&i.key) { return; }
        self.a.label_text = match i.slot { Slot::App(n) => self.a.apps[n].name.clone(), Slot::Chip(n) => self.a.cfg.chips[n].name().into(), _ => "Everything".into() };
        self.a.label_x.to = i.b.cx();
        if self.a.label.p < 0.05 { self.a.label_x = Spring::at(i.b.cx()); }
        self.a.hover = Some(i.key);
        self.a.show_bubble(Bubble::Label);
    }
}

/// Draws every state over the wallpaper into PNG files, without touching the screen.
fn shots(g: Gfx, dir: &str, px: (i32, i32)) -> Result<()> {
    let mut s = Studio::new(g, dir, px)?;
    s.run(3.);
    s.save("bar", None)?;
    s.hover(Some(3));
    s.run(0.08);
    s.save("hover-start", None)?;
    s.run(2.);
    s.save("hover", None)?;
    s.a.show_bubble(Bubble::Peek);
    s.run(2.);
    s.save("peek", None)?;
    s.a.show_bubble(Bubble::Menu);
    let b = s.a.row(1);
    s.a.mouse = (b.cx(), b.cy());
    s.run(2.);
    s.save("menu", None)?;
    s.a.mouse = (-1., -1.);
    s.a.hide_bubble();
    s.run(1.);
    s.a.open.to = 1.;
    s.run(0.09);
    s.save("pour", None)?;
    s.run(2.5);
    s.save("drawer", None)?;
    s.a.query = "pa".into();
    s.a.search();
    s.run(0.5);
    s.save("search", None)?;
    (s.a.open.to, s.a.query) = (0., String::new());
    let w = s.a.g.screen.0;
    for (t, x, y) in [(Tool::Clock, w - 540., 60.), (Tool::Music, w - 452., 262.), (Tool::Volume, w - 660., 262.), (Tool::Battery, w - 660., 440.), (Tool::Load, w - 482., 440.), (Tool::Timer, w - 304., 440.)] { s.a.add_card(t, x, y, false); }
    s.run(4.);
    s.save("widgets", None)
}

/// The same, as a short scripted film: hover, drawer, search, a tool dragged out and then dropped on the bar. 25 frames a second.
fn film(g: Gfx, dir: &str, px: (i32, i32)) -> Result<()> {
    let mut s = Studio::new(g, dir, px)?;
    let (sw, sh, top) = (s.a.g.screen.0, s.a.g.screen.1, s.a.g.screen.1 - s.a.win_h);
    let items: Vec<f32> = s.a.layout().0.iter().map(|i| i.b.cx()).collect();
    let bar = sh - 38.;
    let tile = { let t = s.a.tile(5); (t.cx(), t.cy() + top) };
    let spot = (sw / 2. + 400., sh * 0.42);
    // Where the pointer is, at what second; it eases between these.
    let path = [(0., sw * 0.62, sh * 0.6), (0.9, items[1], bar), (2.6, items[7], bar), (3.3, items[0], bar), (4.0, items[0], bar), (5.9, tile.0, tile.1), (6.2, tile.0, tile.1), (7.3, spot.0, spot.1), (8.6, spot.0, spot.1), (9.6, items[11] + 70., bar - 4.), (10.2, items[11] + 70., bar - 4.), (11., sw * 0.66, sh * 0.62), (11.6, sw * 0.66, sh * 0.62)];
    let (w, h) = Tool::Timer.card();
    let mut step = 0;
    for f in 0..290 {
        let t = f as f32 / 25.;
        let k = path.windows(2).find(|p| t < p[1].0).map_or((path[12].1, path[12].2), |p| { let e = ease((t - p[0].0) / (p[1].0 - p[0].0)); (mix(p[0].1, p[1].1, e), mix(p[0].2, p[1].2, e)) });
        let cue = |at: f32, n: &mut i32, want: i32| { let go = t >= at && *n == want; if go { *n += 1; } go };
        s.a.mouse = (k.0, k.1 - top);
        let on = if k.1 > bar - 26. && s.a.open.to < 0.5 && s.a.cards.is_empty() { s.a.layout().0.iter().position(|i| i.b.has(k.0, i.b.cy())) } else { None };
        s.hover(on);
        if cue(3.6, &mut step, 0) { s.a.open.to = 1.; s.a.ripples.push([items[0], s.a.bar_y() + 28., 0., 0.9]); }
        for (i, q) in ["p", "pa", "pai", ""].into_iter().enumerate() { if cue([4.4, 4.6, 4.8, 5.5][i], &mut step, 1 + i as i32) { s.a.query = q.into(); s.a.search(); } }
        if cue(6.2, &mut step, 5) { s.a.open.to = 0.; s.a.add_card(Tool::Timer, k.0 - w / 2. - M, k.1 - h / 2. - M, true); }
        if (6.2..7.35).contains(&t) || (8.6..9.65).contains(&t) { if let Some(c) = s.a.cards.first_mut() { c.carry(k.0 - w / 2. - M, k.1 - h / 2. - M); } }
        if cue(7.4, &mut step, 6) { let c = &mut s.a.cards[0]; c.ripples.push([c.view().cx(), c.view().cy(), 0., 0.8]); }
        if cue(7.9, &mut step, 7) { s.a.live.timer_left = 640.; }
        if cue(9.65, &mut step, 8) { s.a.cfg.chips.insert(3, Tool::Timer); s.a.cards[0].dying = true; s.a.cards[0].size.to = 0.; s.a.ripples.push([k.0, s.a.bar_y() + 28., 0., 1.2]); s.a.quake = 0.35; }
        s.a.cards.retain(|c| !(c.dying && c.size.p < 0.02));
        s.run(0.04);
        s.n += 1;
        s.save(&format!("f{:04}", s.n), Some(k))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_prefers_what_you_meant() {
        assert!(fuzzy("vsc", "Visual Studio Code").unwrap() > fuzzy("vsc", "Versace").unwrap());
        assert!(fuzzy("chr", "Google Chrome").unwrap() > fuzzy("chr", "Cache Cleaner").unwrap_or(-99));
        assert!(fuzzy("spot", "Spotify").unwrap() > fuzzy("spot", "Sticky Photo Tool").unwrap());
        assert_eq!(fuzzy("zzz", "Spotify"), None);
    }
    #[test]
    fn springs_arrive_and_stop_even_on_slow_frames() {
        for dt in [1. / 144., 1. / 20.] {
            let mut s = Spring { p: 0., v: 0., to: 1. };
            let n = (0..2000).take_while(|_| s.step(dt, 330., 23., 0.002)).count();
            assert!(s.p == 1. && (n as f32 * dt) < 2., "dt {dt}: {} after {n} frames", s.p);
        }
    }
    /// The promise is zero work while nothing happens, so everything must come to rest by itself.
    #[test]
    fn goes_still_after_a_touch() {
        unsafe { let _ = CoInitializeEx(None, COINIT_MULTITHREADED); }
        let g = Gfx::new((1920, 1080), 1.25).unwrap();
        let mut a = App::new(g, Config { chips: ALL.to_vec(), minutes: 25, ..Default::default() }, (vec![], vec![]));
        for t in ALL { a.add_card(t, 100., 100., false); }
        let rest = |a: &mut App| (0..1440).take_while(|_| a.step(1. / 144.) != Pace::Still).count() as f32 / 144.;
        assert!(rest(&mut a) < 5., "never settles after starting");
        (a.hover, a.label_text) = (Some("chip:Volume".into()), "Volume".into());
        a.show_bubble(Bubble::Label);
        assert!(rest(&mut a) < 1.5, "keeps moving under a resting mouse");
        for b in [Bubble::Peek, Bubble::Menu] { a.show_bubble(b); assert!(rest(&mut a) < 1.5, "keeps moving under a {b:?}"); }
        a.hide_bubble();
        assert!(rest(&mut a) < 1.5, "keeps moving after the mouse leaves");
        a.set_open(true);
        assert!(rest(&mut a) < 3., "keeps moving with the drawer open");
    }
    #[test]
    fn settings_survive_a_round_trip() {
        let c = Config { chips: vec![Tool::Timer, Tool::Load], cards: vec![(Tool::Clock, 12., 340., true)], replace: true, used: [("a,b=c".to_string(), 3)].into(), minutes: 40,
            pins: Some(vec![AppSlot { id: r"c:\x\y.exe".into(), name: "Y".into(), open: r"C:\x\Y.lnk".into(), pinned: true, wins: vec![] }]) };
        assert_eq!(Config::parse(&c.text()), c);
        let none = Config { pins: Some(vec![]), minutes: 25, ..Default::default() };
        assert_eq!(Config::parse(&none.text()), none, "unpinning everything must not bring the Windows pins back");
        assert_eq!(Config::parse("rubbish\ncard=Clock,x,1,0\nminutes=9999").minutes, 180);
    }
}
