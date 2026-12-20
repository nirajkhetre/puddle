//! The tools. Each one has three sizes: a chip on the bar, a tile in the drawer and a card on the desktop.
use crate::gfx::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tool { Clock, Music, Volume, Battery, Load, Timer }
pub const ALL: [Tool; 6] = [Tool::Clock, Tool::Music, Tool::Volume, Tool::Battery, Tool::Load, Tool::Timer];

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Live {
    pub time: String, pub date: String, pub volume: f32, pub muted: bool, pub battery: f32, pub charging: bool, pub on_battery: bool, pub cpu: f32, pub ram: f32,
    pub title: String, pub artist: String, pub playing: bool, pub peak: f32, pub timer_total: f32, pub timer_left: f32, pub timer_on: bool,
}

const PLAY: &str = "<path d='M7.5 5.2 L18.5 12 L7.5 18.8 Z'/>";
const PAUSE: &str = "<path d='M8.5 5.5V18.5 M15.5 5.5V18.5'/>";
const NEXT: &str = "<path d='M6 6 L14.5 12 L6 18 Z M18 6V18'/>";
const PREV: &str = "<path d='M18 6 L9.5 12 L18 18 Z M6 6V18'/>";

impl Tool {
    pub fn name(self) -> &'static str { ["Clock", "Music", "Volume", "Battery", "Load", "Timer"][self as usize] }
    pub fn parse(s: &str) -> Option<Tool> { ALL.into_iter().find(|t| t.name().eq_ignore_ascii_case(s)) }
    pub fn icon(self) -> &'static str {
        [
            "<path d='M12 7V12.2L15.4 14.4'/><path d='M12 3.2A8.8 8.8 0 1 1 5.4 6.2'/>",
            "<path d='M9 17.5V6.2L19 4V15.2'/><circle cx='6.4' cy='17.5' r='2.6'/><circle cx='16.4' cy='15.2' r='2.6'/>",
            "<path d='M4 9.6V14.4H7.4L12 18.4V5.6L7.4 9.6Z'/><path d='M15.6 9.2C16.8 10.8 16.8 13.2 15.6 14.8 M18.4 6.6C21 9.8 21 14.2 18.4 17.4'/>",
            "<path d='M12 3C12 3 5.5 10 5.5 14.4A6.5 6.5 0 0 0 18.5 14.4C18.5 10 12 3 12 3Z'/><path d='M12.8 10.4L10.6 14.2H13.6L11.6 17.6'/>",
            "<path d='M3 12C5 7.5 7 7.5 9 12C11 16.5 13 16.5 15 12C17 7.5 19 7.5 21 12'/><path d='M3 18.5C5 16.5 7 16.5 9 18.5C11 20.5 13 20.5 15 18.5C17 16.5 19 16.5 21 18.5'/>",
            "<path d='M6.5 3.5H17.5 M6.5 20.5H17.5 M8 3.5C8 9 16 11 16 16V20.5 M16 3.5C16 9 8 11 8 16V20.5'/>",
        ][self as usize]
    }
    /// How full the liquid is, if this tool has a level.
    pub fn level(self, l: &Live) -> f32 {
        match self {
            Tool::Volume => if l.muted { 0. } else { l.volume },
            Tool::Battery => l.battery,
            Tool::Load => l.ram,
            Tool::Timer => if l.timer_total > 0. { l.timer_left / l.timer_total } else { 1. },
            _ => -1.,
        }
    }
    pub fn value(self, l: &Live) -> String {
        let pc = |v: f32| format!("{:.0}%", v * 100.);
        match self {
            Tool::Clock => l.time.clone(),
            Tool::Music => if l.title.is_empty() { "Quiet".into() } else { l.title.clone() },
            Tool::Volume => if l.muted { "Muted".into() } else { pc(l.volume) },
            Tool::Battery => pc(l.battery),
            Tool::Load => pc(l.cpu),
            Tool::Timer => format!("{}:{:02}", l.timer_left as u32 / 60, l.timer_left as u32 % 60),
        }
    }
    pub fn card(self) -> (f32, f32) { match self { Tool::Clock => (430., 170.), Tool::Music => (330., 128.), _ => (156., 168.) } }
    pub fn chip_width(self, g: &Gfx, l: &Live) -> f32 { 24. + 7. + text_width(g, &self.value(l), 14., 650, 100).min(130.) + 20. }

    pub fn paint_chip(self, p: &Painter, b: R, l: &Live) {
        p.icon(self.icon(), r(b.x + 10., b.cy() - 9., 18., 18.), if self == Tool::Music && l.playing { p.accent() } else { DIM });
        p.text(&self.value(l), r(b.x + 34., b.y, b.w - 40., b.h), 14., 650, 100, 0, WHITE);
    }
    pub fn paint_tile(self, p: &Painter, b: R, l: &Live) {
        let lv = self.level(l);
        p.fill(b, 18., [1., 1., 1., 0.055]);
        if lv > 0.02 {
            let top = b.y + b.h * (1. - lv);
            p.clip(r(b.x, top, b.w, b.h), || p.fill(b, 18., a(p.accent(), 0.30)));
        }
        p.icon(self.icon(), r(b.x + 12., b.y + 12., 20., 20.), WHITE);
        // A song title needs the small line's width; everything else is short enough to be the big one.
        let (big, small) = if self == Tool::Music { (self.name().to_string(), self.value(l)) } else { (self.value(l), self.name().to_string()) };
        p.text(&big, r(b.x + 12., b.y + 35., b.w - 20., 22.), 17., 700, 105, 0, WHITE);
        p.text(&small, r(b.x + 12., b.y + 56., b.w - 20., 18.), 12., 500, 100, 0, DIM);
    }
    /// The card's writing. Called twice, dry in white and under water in ink, so it stays readable across the water line.
    pub fn paint_card(self, p: &Painter, b: R, l: &Live, wet: bool) {
        let (main, soft) = if wet { (INK, a(INK, 0.72)) } else { (WHITE, DIM) };
        match self {
            Tool::Clock => p.text(&l.date, r(b.x, b.y + b.h - 34., b.w, 24.), 17., 650, 112, 1, WHITE),
            Tool::Music => {
                let title = if l.title.is_empty() { "Nothing playing" } else { &l.title };
                p.text(title, r(b.x + 22., b.y + 16., b.w - 44., 26.), 19., 750, 105, 0, main);
                p.text(if l.artist.is_empty() { "Play something and the water moves" } else { &l.artist }, r(b.x + 22., b.y + 42., b.w - 44., 20.), 13., 500, 100, 0, soft);
                for (i, s) in [PREV, if l.playing { PAUSE } else { PLAY }, NEXT].into_iter().enumerate() {
                    let c = music_button(b, i);
                    if i == 1 { p.fill(c, c.h / 2., a(p.accent(), 0.95)); }
                    p.icon(s, r(c.cx() - 10., c.cy() - 10., 20., 20.), if i == 1 { INK } else { WHITE });
                }
            }
            _ => {
                p.icon(self.icon(), r(b.x + 18., b.y + 18., 24., 24.), main);
                p.text(&self.value(l), r(b.x + 18., b.y + 92., b.w - 24., 36.), 31., 850, 112, 0, main);
                let note = match self {
                    Tool::Load => format!("Memory {:.0}%", l.ram * 100.),
                    Tool::Battery if l.charging => "Charging".into(),
                    Tool::Timer => if l.timer_on { "Running" } else { "Click to start" }.into(),
                    _ => self.name().into(),
                };
                p.text(&note, r(b.x + 18., b.y + 126., b.w - 24., 20.), 13., 550, 100, 0, soft);
            }
        }
    }
}
pub fn music_button(b: R, i: usize) -> R { r(b.x + 22. + i as f32 * 48., b.y + b.h - 52., 36., 36.) }
