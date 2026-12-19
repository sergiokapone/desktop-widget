// Мережа: швидкість прийому/віддачі (лічильники IP Helper), графік за 40 с, пінг до pingHost (ICMP).
use crate::card::*;
use crate::gfx::*;
use std::collections::VecDeque;
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Arc;
use std::time::Instant;
use windows::Win32::NetworkManagement::IpHelper::*;

pub struct Net {
    prev: Option<(u64, u64, Instant)>,
    down: VecDeque<f64>,
    up: VecDeque<f64>,
    cur: (f64, f64),
    ping: Arc<AtomicI32>, // -2 ще не відомо, -1 немає мережі, інакше мс
    ping_busy: Arc<AtomicI32>,
}

impl Net {
    pub fn new() -> Net {
        Net { prev: None, down: VecDeque::new(), up: VecDeque::new(), cur: (0.0, 0.0), ping: Arc::new(AtomicI32::new(-2)), ping_busy: Arc::new(AtomicI32::new(0)) }
    }
    fn counters() -> Option<(u64, u64)> {
        unsafe {
            let mut tbl: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            if GetIfTable2(&mut tbl).0 != 0 || tbl.is_null() {
                return None;
            }
            let n = (*tbl).NumEntries as usize;
            let rows = std::slice::from_raw_parts((*tbl).Table.as_ptr(), n);
            let (mut din, mut dout) = (0u64, 0u64);
            for r in rows {
                if r.OperStatus.0 != 1 || r.Type == 24 || r.Type == 131 {
                    continue;
                }
                let d = String::from_utf16_lossy(&r.Description).trim_end_matches('\0').to_string();
                let l = d.to_lowercase();
                if ["loopback", "isatap", "teredo", "6to4", "wfp", "qos", "filter", "virtual", "vethernet", "pseudo", "tap", "bluetooth"].iter().any(|x| l.contains(x)) {
                    continue;
                }
                din += r.InOctets;
                dout += r.OutOctets;
            }
            FreeMibTable(tbl as *const _);
            Some((din, dout))
        }
    }
}

fn rate(b: f64) -> String {
    if b < 1024.0 {
        format!("{} Б/с", b as i64)
    } else if b < 1048576.0 {
        format!("{} КБ/с", num(b / 1024.0, 1, true))
    } else {
        format!("{} МБ/с", num(b / 1048576.0, 1, false))
    }
}

pub fn do_ping(host: &str) -> i32 {
    ping_ms(host, 1500)
}

pub fn ping_ms(host: &str, timeout: u32) -> i32 {
    let ip = host.parse::<std::net::Ipv4Addr>().ok().or_else(|| {
        (host, 0).to_socket_addrs().ok()?.find_map(|a| match a.ip() {
            std::net::IpAddr::V4(v) => Some(v),
            _ => None,
        })
    });
    let Some(ip) = ip else { return -1 };
    unsafe {
        let Ok(h) = IcmpCreateFile() else { return -1 };
        let data = [0u8; 8];
        let mut buf = vec![0u8; 256];
        let dest = u32::from_ne_bytes(ip.octets());
        let n = IcmpSendEcho(h, dest, data.as_ptr() as *const _, data.len() as u16, None, buf.as_mut_ptr() as *mut _, buf.len() as u32, timeout);
        let _ = IcmpCloseHandle(h);
        if n > 0 {
            let r = &*(buf.as_ptr() as *const ICMP_ECHO_REPLY);
            if r.Status == 0 {
                return r.RoundTripTime as i32;
            }
        }
        -1
    }
}

impl Card for Net {
    fn key(&self) -> String {
        "net".into()
    }
    fn title(&self) -> Option<String> {
        Some("Мережа".into())
    }
    fn tick(&mut self, env: &mut Env) {
        if let Some((i, o)) = Net::counters() {
            let now = Instant::now();
            if let Some((pi, po, pt)) = self.prev {
                let dt = now.duration_since(pt).as_secs_f64().max(0.2);
                self.cur = ((i.saturating_sub(pi)) as f64 / dt, (o.saturating_sub(po)) as f64 / dt);
                self.down.push_back(self.cur.0);
                self.up.push_back(self.cur.1);
                while self.down.len() > 40 {
                    self.down.pop_front();
                    self.up.pop_front();
                }
            }
            self.prev = Some((i, o, now));
        }
        if env.tick % 3 == 0 && self.ping_busy.swap(1, Ordering::SeqCst) == 0 {
            let (p, b, host) = (self.ping.clone(), self.ping_busy.clone(), env.cfg.s("pingHost", "1.1.1.1"));
            std::thread::spawn(move || {
                p.store(do_ping(&host), Ordering::SeqCst);
                b.store(0, Ordering::SeqCst);
            });
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, env: &Env) -> f32 {
        let t12 = T::new(12.0).semi();
        let tp = T::new(9.5);
        let row_h = cv.line_h(&t12);
        let (gh, gm_t, gm_b) = (22.0, 3.0, 2.0);
        let total = row_h + gm_t + gh + gm_b + cv.line_h(&tp);
        if cv.dry {
            return total;
        }
        cv.text(&t12.clone().c("#47A8FF"), &format!("↓ {}", rate(self.cur.0)), 0.0, 0.0, w / 2.0);
        cv.text(&t12.clone().c("#47C97A"), &format!("↑ {}", rate(self.cur.1)), w / 2.0, 0.0, w / 2.0);
        let (cw, y0) = (env.cfg.width() - 18.0, row_h + gm_t);
        let mut mx = 51200.0f64;
        for v in self.down.iter().chain(self.up.iter()) {
            mx = mx.max(*v);
        }
        let pts = |series: &VecDeque<f64>| -> Vec<(f32, f32)> {
            let n = series.len();
            series.iter().enumerate().map(|(i, v)| (cw - (n - 1 - i) as f32 * (cw / 39.0), y0 + gh - 1.0 - (gh - 2.0) * (*v / mx) as f32)).collect()
        };
        cv.polyline(&pts(&self.down), hex("#47A8FF"), 1.2);
        cv.polyline(&pts(&self.up), hex("#47C97A"), 1.2);
        let p = self.ping.load(Ordering::SeqCst);
        let (txt, col) = if p == -2 {
            ("Пінг…".to_string(), "#8A97A6")
        } else if p < 0 {
            ("Немає мережі".to_string(), "#FF5A4D")
        } else {
            (format!("Пінг {p} мс"), if p < 50 { "#47C97A" } else if p < 120 { "#FFB547" } else { "#FF5A4D" })
        };
        cv.text(&tp.c(col), &txt, 0.0, y0 + gh + gm_b, w);
        total
    }
}
