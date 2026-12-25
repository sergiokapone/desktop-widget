pub mod air;
pub mod arxiv;
pub mod alert;
pub mod battery;
pub mod calendar;
pub mod clock;
pub mod date;
pub mod drives;
pub mod gauges;
pub mod github;
pub mod hist;
pub mod light;
pub mod lostfilm;
pub mod media;
pub mod moon;
pub mod net;
pub mod phone;
pub mod procs;
pub mod rates;
pub mod rec;
pub mod space;
pub mod timer;
pub mod tv;
pub mod weather;
pub mod windows;

use crate::card::*;

/// Усі картки в порядку cardMap зі старого віджета: спочатку основні, далі додаткові
pub fn build(env: &Env) -> Vec<Box<dyn Card>> {
    let mut v: Vec<Box<dyn Card>> = Vec::new();
    v.push(Box::new(clock::Clock));
    v.push(Box::new(weather::Weather::new(env)));
    v.push(Box::new(calendar::Calendar::new()));
    v.push(Box::new(date::DateCard::new(env)));
    v.push(Box::new(battery::Battery::new()));
    v.push(Box::new(gauges::Gauges::new()));
    v.push(Box::new(drives::Drives::new()));
    v.push(Box::new(light::Light::new(env)));
    v.push(Box::new(alert::Alert::new(env)));
    v.push(Box::new(air::Air::new()));
    v.push(Box::new(rates::Rates::new()));
    v.push(Box::new(lostfilm::LostFilm::new()));
    v.push(Box::new(arxiv::Arxiv::new()));
    v.push(Box::new(github::Github::new()));
    v.push(Box::new(net::Net::new()));
    v.push(Box::new(moon::Moon));
    v.push(Box::new(space::Space::new()));
    v.push(Box::new(procs::Procs::new()));
    v.push(Box::new(hist::Hist::new()));
    v.extend(phone::build(env));
    v.push(Box::new(media::Media::new()));
    v.extend(tv::build(env));
    v.push(Box::new(timer::Timer::new()));
    v.push(Box::new(rec::Rec::new(env)));
    v.push(Box::new(windows::Windows::new()));
    v
}
