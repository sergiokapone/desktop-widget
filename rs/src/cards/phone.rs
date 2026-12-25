// Телефон через ADB: заряд, температура, Wi-Fi, мережа оператора; кнопки «знайти телефон» і scrcpy.
// Пошук телефона як у PowerShell-версії: відомий serial/IP -> mDNS -> ARP за MAC -> запам'ятований порт -> сканування портів.
use crate::card::*;
use crate::gfx::*;
use chrono::{DateTime, Local};
use regex::Regex;
use std::net::{Ipv4Addr, SocketAddr, TcpStream, UdpSocket};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const NO_WINDOW: u32 = 0x0800_0000;

fn which(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.exists()))
}

pub fn find_adb(env: &Env) -> Option<PathBuf> {
    let c = env.cfg.s("adbPath", "");
    for p in [PathBuf::from(&c), env.root.join("platform-tools").join("adb.exe")] {
        if !p.as_os_str().is_empty() && p.exists() {
            return Some(p);
        }
    }
    which("adb.exe")
}

fn find_scrcpy(env: &Env) -> Option<PathBuf> {
    let c = env.cfg.s("scrcpyPath", "");
    let par = env.root.parent().map(|p| p.join("scrcpy").join("scrcpy.exe"));
    for p in [Some(PathBuf::from(&c)), Some(env.root.join("scrcpy").join("scrcpy.exe")), par].into_iter().flatten() {
        if !p.as_os_str().is_empty() && p.exists() {
            return Some(p);
        }
    }
    which("scrcpy.exe")
}

fn run(exe: &Path, args: &[&str]) -> String {
    Command::new(exe).args(args).stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(NO_WINDOW).output().map(|o| String::from_utf8_lossy(&o.stdout).replace('\r', "")).unwrap_or_default()
}

// ---------------------------------------------------------------- пошук телефона (фоновий потік)

struct Job {
    adb: PathBuf,
    ips: Vec<String>,
    serial: String,
    hw: String,
    port: String,
    last_ip: String,
    mac: String,
    scan: bool,    // чи можна цього разу перебирати порти
    scanned: bool, // перебрали всі, adb не знайшли
}

/// Які з портів відкриті. Усі з'єднання починає й чекає один потік (неблокуючі сокети + WSAPoll): потік на кожен порт коштував десятки секунд процесора
fn open_ports(h: &str, ports: std::ops::RangeInclusive<u16>, ms: u64) -> Vec<u16> {
    use windows::Win32::Networking::WinSock::*;
    let Ok(ip) = h.parse::<Ipv4Addr>() else { return vec![] };
    let mut open = Vec::new();
    unsafe {
        let mut wd = WSADATA::default();
        if WSAStartup(0x0202, &mut wd) != 0 {
            return open;
        }
        let mut wait: Vec<(WSAPOLLFD, u16)> = Vec::new();
        for pt in ports {
            let Ok(s) = socket(AF_INET.0 as i32, SOCK_STREAM, IPPROTO_TCP.0) else { continue };
            let mut on = 1u32;
            let sa = SOCKADDR_IN { sin_family: AF_INET, sin_port: pt.to_be(), sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(ip.octets()) } }, ..Default::default() };
            if ioctlsocket(s, FIONBIO, &mut on) != 0 {
                closesocket(s);
            } else if connect(s, &sa as *const _ as *const SOCKADDR, std::mem::size_of::<SOCKADDR_IN>() as i32) == 0 {
                open.push(pt);
                closesocket(s);
            } else if WSAGetLastError() == WSAEWOULDBLOCK {
                wait.push((WSAPOLLFD { fd: s, events: POLLWRNORM, revents: WSAPOLL_EVENT_FLAGS(0) }, pt));
            } else {
                closesocket(s);
            }
        }
        let end = Instant::now() + Duration::from_millis(ms);
        while !wait.is_empty() {
            let left = end.saturating_duration_since(Instant::now()).as_millis() as i32;
            let mut fds: Vec<WSAPOLLFD> = wait.iter().map(|w| w.0).collect();
            if left == 0 || WSAPoll(fds.as_mut_ptr(), fds.len() as u32, left) <= 0 {
                break;
            }
            let mut i = 0;
            wait.retain(|(f, pt)| {
                let r = fds[i].revents.0;
                i += 1;
                if r == 0 {
                    return true;
                }
                if r & (POLLERR.0 | POLLHUP.0 | POLLNVAL.0) == 0 {
                    open.push(*pt);
                }
                closesocket(f.fd);
                false
            });
            // відмови приходять урозсип: не прокидатися на кожну окремо
            std::thread::sleep(Duration::from_millis(15));
        }
        for (f, _) in wait {
            closesocket(f.fd);
        }
        WSACleanup();
    }
    open.sort_unstable();
    open
}

fn test_port(h: &str, pt: u16, ms: u64) -> bool {
    h.parse::<Ipv4Addr>().ok().map_or(false, |ip| TcpStream::connect_timeout(&SocketAddr::new(ip.into(), pt), Duration::from_millis(ms)).is_ok())
}

fn arp() -> Vec<(String, String)> {
    let out = Command::new("arp.exe").arg("-a").stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(NO_WINDOW).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let re = Regex::new(r"(?i)^\s*(\d+\.\d+\.\d+\.\d+)\s+([0-9a-f]{2}(?:-[0-9a-f]{2}){5})\s").unwrap();
    out.lines().filter_map(|l| re.captures(l).map(|c| (c[1].to_string(), c[2].to_lowercase()))).collect()
}

fn read_name(buf: &[u8], off: &mut usize) -> String {
    let (mut o, mut lbls, mut jumped, mut end, mut hops) = (*off, Vec::new(), false, *off, 0);
    while o < buf.len() && hops < 16 {
        let ln = buf[o] as usize;
        if ln == 0 {
            if !jumped {
                end = o + 1;
            }
            break;
        }
        if ln & 0xC0 == 0xC0 {
            if o + 1 >= buf.len() {
                break;
            }
            if !jumped {
                end = o + 2;
                jumped = true;
            }
            o = ((ln & 0x3F) << 8) | buf[o + 1] as usize;
            hops += 1;
            continue;
        }
        o += 1;
        if o + ln > buf.len() {
            break;
        }
        lbls.push(String::from_utf8_lossy(&buf[o..o + ln]).to_string());
        o += ln;
    }
    *off = end;
    lbls.join(".")
}

struct Mdns {
    ip: String,
    port: u16,
    serial: String,
}

fn local_ipv4s(refip: Option<Ipv4Addr>) -> Vec<Ipv4Addr> {
    use windows::Win32::NetworkManagement::IpHelper::*;
    use windows::Win32::Networking::WinSock::*;
    let (mut matched, mut other) = (Vec::new(), Vec::new());
    unsafe {
        let mut len = 32768u32;
        let mut buf = vec![0u8; len as usize];
        let flags = GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST | GAA_FLAG_SKIP_DNS_SERVER;
        if GetAdaptersAddresses(AF_INET.0 as u32, flags, None, Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH), &mut len) != 0 {
            return vec![];
        }
        let mut a = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
        while !a.is_null() {
            let ad = &*a;
            if ad.OperStatus == windows::Win32::NetworkManagement::Ndis::IfOperStatusUp && ad.IfType != 24 {
                let mut u = ad.FirstUnicastAddress;
                while !u.is_null() {
                    let ua = &*u;
                    let sa = ua.Address.lpSockaddr;
                    if !sa.is_null() && (*sa).sa_family == AF_INET {
                        let sin = &*(sa as *const SOCKADDR_IN);
                        let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.S_un.S_addr));
                        if !(ip.octets()[0] == 169 && ip.octets()[1] == 254) {
                            let mask = if ua.OnLinkPrefixLength == 0 { 0 } else { u32::MAX << (32 - ua.OnLinkPrefixLength as u32) };
                            if refip.map_or(false, |r| u32::from(r) & mask == u32::from(ip) & mask) {
                                matched.push(ip);
                            } else {
                                other.push(ip);
                            }
                        }
                    }
                    u = ua.Next;
                }
            }
            a = ad.Next;
        }
    }
    if matched.is_empty() {
        other
    } else {
        matched
    }
}

impl Job {
    fn adb(&self, args: &[&str]) -> String {
        run(&self.adb, args)
    }
    fn get_hw(&self, sr: &str) -> String {
        self.adb(&["-s", sr, "shell", "getprop", "ro.serialno"]).trim().to_string()
    }
    fn get_dev(&self) -> Vec<String> {
        let re_off = Regex::new(r"^(\d+\.\d+\.\d+\.\d+):\d+\s+offline").unwrap();
        for l in self.adb(&["devices"]).lines().skip(1) {
            if let Some(c) = re_off.captures(l) {
                if self.ips.is_empty() || self.ips.contains(&c[1].to_string()) {
                    let t = l.split_whitespace().next().unwrap_or("");
                    self.adb(&["disconnect", t]);
                }
            }
        }
        let all: Vec<String> = self.adb(&["devices"]).lines().skip(1).filter(|l| l.trim_end().ends_with("device") && l.contains(char::is_whitespace)).filter_map(|l| l.split_whitespace().next().map(|s| s.to_string())).collect();
        let mut live = Vec::new();
        for sr in all {
            if !self.serial.is_empty() && sr == self.serial {
                live.push(sr);
                continue;
            }
            if let Some((h, pt)) = sr.rsplit_once(':') {
                let ok = if !self.hw.is_empty() { self.get_hw(&sr) == self.hw } else { self.ips.iter().any(|x| x == h) || self.ips.is_empty() };
                if !ok {
                    continue;
                }
                if test_port(h, pt.parse().unwrap_or(0), 800) {
                    live.push(sr);
                } else {
                    self.adb(&["disconnect", &sr]);
                }
            } else {
                if !self.hw.is_empty() {
                    if self.get_hw(&sr) == self.hw {
                        live.push(sr);
                    }
                    continue;
                }
                if self.ips.is_empty() {
                    live.push(sr);
                    continue;
                }
                let wl = self.adb(&["-s", &sr, "shell", "ip -4 addr show wlan0"]).replace('\n', " ");
                if self.ips.iter().any(|x| wl.contains(&format!("inet {x}/")) || wl.contains(&format!("inet  {x}/"))) {
                    live.push(sr);
                }
            }
        }
        live
    }
    fn on_lan(&self, h: &str) -> bool {
        crate::cards::net::ping_ms(h, 400) >= 0 || arp().iter().any(|a| a.0 == h)
    }
    fn mdns(&self) -> Vec<Mdns> {
        let mut out: Vec<Mdns> = Vec::new();
        let re_srv = Regex::new(r"^\s*(\S+)\s+_adb-tls-connect\._tcp\.?\s+(\d+\.\d+\.\d+\.\d+):(\d+)").unwrap();
        let re_ser = Regex::new(r"^adb-(.+)-[^-]+$").unwrap();
        let ser_of = |inst: &str| re_ser.captures(inst).map(|c| c[1].to_string()).unwrap_or_default();
        let add = |out: &mut Vec<Mdns>, ip: String, port: u16, serial: String| {
            if !out.iter().any(|m| m.ip == ip && m.port == port) {
                out.push(Mdns { ip, port, serial });
            }
        };
        for l in self.adb(&["mdns", "services"]).lines().skip(1) {
            if let Some(c) = re_srv.captures(l) {
                add(&mut out, c[2].to_string(), c[3].parse().unwrap_or(0), ser_of(&c[1]));
            }
        }
        // прямий UDP mDNS-запит з інтерфейсу потрібної підмережі
        let refip = self.ips.first().and_then(|s| s.parse::<Ipv4Addr>().ok());
        let mut q: Vec<u8> = vec![0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for lb in ["_adb-tls-connect", "_tcp", "local"] {
            q.push(lb.len() as u8);
            q.extend(lb.as_bytes());
        }
        q.extend([0, 0, 12, 0x80, 1]);
        for lip in local_ipv4s(refip) {
            let Ok(sock) = UdpSocket::bind((lip, 0)) else { continue };
            let _ = sock.set_read_timeout(Some(Duration::from_millis(600)));
            let dest = ("224.0.0.251", 5353);
            let _ = sock.send_to(&q, dest);
            std::thread::sleep(Duration::from_millis(250));
            let _ = sock.send_to(&q, dest);
            let t0 = Instant::now();
            let mut pkt = vec![0u8; 4096];
            while t0.elapsed() < Duration::from_millis(1500) {
                let Ok((n, from)) = sock.recv_from(&mut pkt) else { break };
                let p = &pkt[..n];
                if n < 12 {
                    continue;
                }
                let u16at = |i: usize| ((p[i] as usize) << 8) | p[i + 1] as usize;
                let qd = u16at(4);
                let rrs = u16at(6) + u16at(8) + u16at(10);
                let mut off = 12;
                for _ in 0..qd {
                    if off >= n {
                        break;
                    }
                    read_name(p, &mut off);
                    off += 4;
                }
                let (mut srvs, mut arecs): (Vec<(String, u16, String)>, Vec<(String, String)>) = (vec![], vec![]);
                for _ in 0..rrs {
                    if off + 10 > n {
                        break;
                    }
                    let rn = read_name(p, &mut off);
                    if off + 10 > n {
                        break;
                    }
                    let rt = u16at(off);
                    let rl = u16at(off + 8);
                    off += 10;
                    let ro = off;
                    if ro + rl > n {
                        break;
                    }
                    if rt == 33 && rl >= 7 {
                        let pt = u16at(ro + 4) as u16;
                        let mut ho = ro + 6;
                        let tgt = read_name(p, &mut ho).to_lowercase();
                        srvs.push((rn, pt, tgt));
                    } else if rt == 1 && rl == 4 {
                        arecs.push((rn.to_lowercase(), format!("{}.{}.{}.{}", p[ro], p[ro + 1], p[ro + 2], p[ro + 3])));
                    }
                    off += rl;
                }
                for (name, port, host) in srvs {
                    let mip = arecs.iter().find(|a| a.0 == host).map(|a| a.1.clone()).unwrap_or_else(|| from.ip().to_string());
                    let inst = name.split('.').next().unwrap_or("").to_string();
                    add(&mut out, mip, port, ser_of(&inst));
                }
                if !self.hw.is_empty() && out.iter().any(|m| m.serial == self.hw) {
                    break;
                }
            }
        }
        out
    }

    fn find(&mut self, cache: &Path) -> String {
        let st_old = std::fs::read_to_string(cache).unwrap_or_default();
        let mut devs = self.get_dev();
        if devs.is_empty() {
            let md = self.mdns();
            let cands: Vec<&Mdns> = if !self.hw.is_empty() {
                md.iter().filter(|m| m.serial == self.hw).chain(md.iter().filter(|m| m.serial != self.hw && self.ips.contains(&m.ip))).collect()
            } else if !self.ips.is_empty() {
                md.iter().filter(|m| self.ips.contains(&m.ip)).collect()
            } else {
                md.iter().collect()
            };
            for mc in cands {
                self.adb(&["connect", &format!("{}:{}", mc.ip, mc.port)]);
                devs = self.get_dev();
                if !devs.is_empty() {
                    break;
                }
            }
        }
        if devs.is_empty() && !self.ips.is_empty() {
            if !self.mac.is_empty() {
                let mut nip: Vec<String> = arp().into_iter().filter(|a| a.1 == self.mac).map(|a| a.0).collect();
                if nip.is_empty() {
                    let pre = self.ips[0].rsplit_once('.').map(|x| x.0.to_string()).unwrap_or_default();
                    let hs: Vec<_> = (1..=254).map(|i| {
                        let h = format!("{pre}.{i}");
                        std::thread::spawn(move || crate::cards::net::ping_ms(&h, 400))
                    }).collect();
                    for h in hs {
                        let _ = h.join();
                    }
                    nip = arp().into_iter().filter(|a| a.1 == self.mac).map(|a| a.0).collect();
                }
                let mut v = nip;
                v.extend(self.ips.clone());
                v.dedup();
                self.ips = v;
            }
            'byip: for x in self.ips.clone() {
                if !self.port.is_empty() {
                    self.adb(&["connect", &format!("{x}:{}", self.port)]);
                    devs = self.get_dev();
                    if !devs.is_empty() {
                        break 'byip;
                    }
                }
                if !self.on_lan(&x) {
                    continue;
                }
                if test_port(&x, 5555, 800) {
                    self.adb(&["connect", &format!("{x}:5555")]);
                    devs = self.get_dev();
                    if !devs.is_empty() {
                        break 'byip;
                    }
                }
                if !self.scan {
                    continue;
                }
                self.scanned = true;
                let mut sp = 30000u32;
                while sp < 65536 {
                    let en = (sp + 399).min(65535);
                    let found = open_ports(&x, sp as u16..=en as u16, 500);
                    for pt in found {
                        self.adb(&["connect", &format!("{x}:{pt}")]);
                        devs = self.get_dev();
                        if !devs.is_empty() {
                            break 'byip;
                        }
                    }
                    sp += 400;
                }
            }
        }
        let cmd = "getprop ro.product.model; echo @@BAT; dumpsys battery; echo @@WIFI; dumpsys wifi | grep -m1 mWifiInfo; echo @@TEL; dumpsys telephony.registry | grep -E 'mServiceState=|mSignalStrength=' | head -4; echo @@BS; dumpsys batterystats | grep -i -m4 'time remaining'";
        let re_lv = Regex::new(r"level:\s*\d+").unwrap();
        for s in devs {
            let o = self.adb(&["-s", &s, "shell", cmd]);
            if !re_lv.is_match(&o) {
                continue;
            }
            let mut nh = self.get_hw(&s);
            if nh.is_empty() {
                nh = self.hw.clone();
            }
            if let Some((h, pt)) = s.rsplit_once(':') {
                self.port = pt.to_string();
                self.last_ip = h.to_string();
                if let Some(m) = arp().into_iter().find(|a| a.0 == self.last_ip) {
                    self.mac = m.1;
                }
            }
            let nv = format!("{}\r\n{}\r\n{}\r\n{}\r\n", self.port, nh, self.last_ip, self.mac);
            if nv.replace("\r\n", "|") != st_old.replace("\r\n", "|").replace('\n', "|") {
                let _ = std::fs::write(cache, nv);
            }
            return format!("{o}\n@@SER:{s}");
        }
        if self.scanned { "NODEV|SCAN".into() } else { "NODEV".into() }
    }
}

// ---------------------------------------------------------------- картка

pub struct Phone {
    key: String,
    ip: String,
    name: String,
    serial: String,
    cache: PathBuf,
    adb: Option<PathBuf>,
    scrcpy: Option<PathBuf>,
    active: String,
    connected: bool,
    busy: bool,
    next: Option<DateTime<Local>>,
    scan_next: Option<DateTime<Local>>, // коли знову можна перебирати порти
    scan_fail: u32,
    model: String,
    pct: String,
    txt: String,
    fill: Option<(i32, bool, bool)>, // рівень, заряджається, є
    l2: String,
    l3: String,
    l4: String,
    warn: u8,
}

impl Phone {
    pub fn new(idx: usize, ip: String, name: String, serial: String, env: &Env) -> Phone {
        let cache_name = if ip.is_empty() { "last-phone-port.txt".to_string() } else { format!("last-phone-port-{}.txt", ip.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect::<String>()) };
        Phone {
            key: if idx == 1 { "phone".into() } else { format!("phone{idx}") },
            ip,
            name,
            serial,
            cache: env.root.join(cache_name),
            adb: find_adb(env),
            scrcpy: find_scrcpy(env),
            active: String::new(),
            connected: false,
            busy: false,
            next: None,
            scan_next: None,
            scan_fail: 0,
            model: String::new(),
            pct: "--".into(),
            txt: "Телефон".into(),
            fill: None,
            l2: String::new(),
            l3: String::new(),
            l4: String::new(),
            warn: 0,
        }
    }
    #[allow(dead_code)]
    pub fn has_adb(&self) -> bool {
        self.adb.is_some()
    }
}

/// список телефонів із config.json: phones = [{ip, name, serial}] або один із phoneIp/phoneName
pub fn build(env: &Env) -> Vec<Box<dyn Card>> {
    let mut v: Vec<Box<dyn Card>> = Vec::new();
    if find_adb(env).is_none() {
        return v;
    }
    let ph = env.cfg.arr("phones");
    let mut list: Vec<(String, String, String)> = ph.iter().map(|p| (p["ip"].as_str().unwrap_or("").into(), p["name"].as_str().unwrap_or("").into(), p["serial"].as_str().unwrap_or("").into())).collect();
    if list.is_empty() {
        list.push((env.cfg.s("phoneIp", ""), env.cfg.s("phoneName", ""), String::new()));
    }
    for (i, (ip, name, serial)) in list.into_iter().enumerate() {
        v.push(Box::new(Phone::new(i + 1, ip, name, serial, env)));
    }
    v
}

impl Card for Phone {
    fn key(&self) -> String {
        self.key.clone()
    }
    fn title(&self) -> Option<String> {
        Some(if !self.name.is_empty() {
            format!("Телефон · {}", self.name)
        } else if !self.model.is_empty() {
            format!("Телефон · {}", self.model)
        } else {
            "Телефон".into()
        })
    }
    fn visible(&self) -> bool {
        self.connected
    }
    fn warn(&self) -> u8 {
        self.warn
    }
    fn refresh(&mut self) {
        self.next = None;
        self.scan_next = None;
        self.scan_fail = 0;
    }
    fn tick(&mut self, env: &mut Env) {
        if self.busy || !self.next.map_or(true, |n| env.now >= n) {
            return;
        }
        let Some(adb) = self.adb.clone() else { return };
        self.busy = true;
        self.next = Some(env.now + chrono::Duration::minutes(env.cfg.i("phoneMinutes", 2).max(1)));
        let st = std::fs::read_to_string(&self.cache).unwrap_or_default();
        let l: Vec<String> = st.lines().map(|s| s.trim().to_string()).collect();
        let g = |i: usize| l.get(i).cloned().unwrap_or_default();
        let (port, hw, last_ip, mac) = (g(0), g(1), g(2), g(3));
        let mut ips: Vec<String> = Vec::new();
        for x in [last_ip.clone(), self.ip.clone()] {
            if !x.is_empty() && !ips.contains(&x) {
                ips.push(x);
            }
        }
        let (cache, serial) = (self.cache.clone(), self.serial.clone());
        let scan = self.scan_next.map_or(true, |n| env.now >= n);
        env.spawn(&format!("{}|", self.key), move || {
            let mut j = Job { adb, ips, serial, hw, port, last_ip, mac, scan, scanned: false };
            Ok(j.find(&cache))
        });
    }
    fn data(&mut self, sub: &str, res: Result<String, String>, env: &mut Env) {
        if sub == "find" {
            return;
        }
        self.busy = false;
        let t = res.unwrap_or_default();
        let re_lv = Regex::new(r"level:\s*(\d+)").unwrap();
        let Some(lv) = re_lv.captures(&t).and_then(|c| c[1].parse::<i32>().ok()) else {
            self.active.clear();
            self.pct = "--".into();
            self.txt = "Не підключено".into();
            self.fill = None;
            self.warn = 0;
            self.connected = false;
            if t.ends_with("|SCAN") {
                // телефон у мережі, а налагодження вимкнене: перебір портів дорогий, тож далі дедалі рідше (30 хв, 1, 2, 4 год);
                // звичайний пошук (mDNS, останній порт, 5555) триває кожні 5 хв і знайде телефон раніше
                self.scan_next = Some(env.now + chrono::Duration::minutes(30 << self.scan_fail.min(3)));
                self.scan_fail += 1;
            }
            if !self.ip.is_empty() {
                self.next = Some(env.now + chrono::Duration::minutes(5));
            }
            return;
        };
        self.connected = true;
        self.scan_next = None;
        self.scan_fail = 0;
        let cap = |re: &str| Regex::new(re).unwrap().captures(&t);
        self.active = cap(r"(?m)^@@SER:(.+)$").map(|c| c[1].trim().to_string()).unwrap_or_default();
        if self.name.is_empty() {
            if let Some(c) = cap(r"^\s*([^\r\n@][^\r\n]*)") {
                self.model = c[1].trim().to_string();
            }
        }
        let stc = cap(r"status:\s*(\d+)").and_then(|c| c[1].parse::<i32>().ok()).unwrap_or(0);
        let plug = cap(r"(AC|USB|Wireless) powered:\s*true").is_some();
        let chg = stc == 2 || plug;
        let tp = cap(r"temperature:\s*(-?\d+)").and_then(|c| c[1].parse::<f64>().ok()).map(|x| x / 10.0);
        let low = env.cfg.i("batLow", 20);
        self.warn = if chg { 0 } else if lv as i64 <= low { 2 } else if lv as f64 <= low as f64 * 1.5 { 1 } else { 0 };
        self.pct = format!("{lv}%");
        self.fill = Some((lv, chg, true));
        let mut vv = cap(r"(?m)^\s*voltage:\s*(\d+)").and_then(|c| c[1].parse::<f64>().ok()).map(|x| x / 1000.0).unwrap_or(0.0);
        if vv > 100.0 {
            vv /= 1000.0;
        }
        let mut tr = String::new();
        if let Some(c) = cap(r"(?i)(charge|battery|discharge) time remaining:\s*\+?(?:(\d+)d)?\s*(?:(\d+)h)?\s*(?:(\d+)m)?") {
            let n = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
            let mins = 1440.0 * n(2) + 60.0 * n(3) + n(4);
            if mins > 0.0 {
                tr = format!("{}{}", if chg { "до повного " } else { "ще " }, fmt_span(mins).unwrap_or_default());
            }
        }
        let mc = cap(r"Max charging current:\s*(\d+)").and_then(|c| c[1].parse::<f64>().ok()).map(|x| x / 1e6).unwrap_or(0.0);
        let mut l2 = vec![tr];
        if vv > 0.0 {
            l2.push(format!("{} В", num(vv, 2, false)));
        }
        if mc > 0.05 {
            l2.push(format!("до {} А", num(mc, 1, false)));
        }
        self.l2 = l2.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        self.l3 = match cap(r#"SSID:\s*"([^"]+)"[^\r\n]*?RSSI:\s*(-?\d+)"#) {
            Some(c) => format!("Wi-Fi {} · {} дБм", &c[1], &c[2]),
            None => "Wi-Fi не підключено".into(),
        };
        let mut tel = String::new();
        if let Some(c) = cap(r"(?s)@@TEL(.*?)@@BS") {
            let ts = c[1].to_string();
            let re_op = Regex::new(r"mOperatorAlphaLong=([^,}]+)").unwrap();
            let op_found = re_op.captures_iter(&ts).map(|c| c[1].to_string()).find(|s| s != "null");
            if let Some(op) = op_found {
                let tech = Regex::new(r"getRilVoiceRadioTechnology=\d+\((\w+)\)").unwrap().captures(&ts).map(|c| c[1].to_string()).unwrap_or_default();
                let lvl = Regex::new(r"mSignalStrength=.*?level=(\d)").unwrap().captures(&ts).map(|c| c[1].to_string());
                tel = op + &if !tech.is_empty() && tech != "Unknown" { format!(" · {tech}") } else { String::new() } + &lvl.map(|l| format!(" · сигнал {l}/4")).unwrap_or_default();
            }
        }
        self.l4 = if tel.is_empty() { "Мобільна мережа: немає".into() } else { tel };
        self.txt = format!("{}{}", if stc == 5 { "Заряджено" } else if chg { "Заряджається" } else { "Від батареї" }, tp.map(|t| format!(" · {}°", num(t, 1, true))).unwrap_or_default());
    }
    fn click(&mut self, id: i32, env: &mut Env) {
        let Some(adb) = self.adb.clone() else { return };
        if self.active.is_empty() {
            return;
        }
        let ser = self.active.clone();
        match id {
            1 => {
                let title = if self.name.is_empty() { "Телефон".to_string() } else { self.name.clone() };
                env.log(&format!("phone find ({} / {ser})", self.key));
                env.toast.push(("Пошук телефона".into(), format!("Надсилаю сигнал на {title}…")));
                let vib = "(cmd vibrator_manager synced oneshot 600 2>/dev/null || cmd vibrator vibrate 600 2>/dev/null || true)";
                let post = |n: i32| format!("cmd notification post -t \"Пошук телефона\" \"dw_find_{n}\" \"Телефон тут!\" 2>/dev/null || true");
                let c = format!("input keyevent KEYCODE_WAKEUP; cmd media_session volume --stream 5 --adj raise 2>/dev/null || true; cmd media_session volume --stream 5 --adj raise 2>/dev/null || true; {}; {vib}; sleep 0.9; {}; {vib}; sleep 0.9; {vib}", post(1), post(2));
                env.spawn(&format!("{}|find", self.key), move || {
                    run(&adb, &["-s", &ser, "shell", &c]);
                    Ok("OK".into())
                });
            }
            2 => {
                let Some(sc) = self.scrcpy.clone() else { return };
                let title = if self.name.is_empty() { ser.clone() } else { self.name.clone() };
                let mut cmd = Command::new(&sc);
                cmd.args(["-s", &ser, "--window-title", &title]).env("ADB", &adb).creation_flags(NO_WINDOW);
                if let Some(d) = sc.parent() {
                    cmd.current_dir(d);
                }
                match cmd.spawn() {
                    Ok(_) => env.log(&format!("phone scrcpy ({} / {ser})", self.key)),
                    Err(e) => env.log(&format!("phone scrcpy fail: {e}")),
                }
            }
            _ => {}
        }
    }
    fn content(&mut self, cv: &mut Cv, w: f32, _env: &Env) -> f32 {
        let tp = T::new(18.0).light();
        let tt = T::new(9.5).op(0.85);
        let tl = T::new(9.5).op(0.85).trim();
        let icon = T::new(13.0).mdl();
        let st_h = cv.line_h(&tp) + cv.line_h(&tt);
        let top_h = st_h.max(14.0);
        let lh = cv.line_h(&tl);
        let line_h = |s: &str| if s.is_empty() { 0.0 } else { lh };
        let y2 = top_h + 3.0;
        let y3 = y2 + line_h(&self.l2) + 3.0;
        let y4 = y3 + line_h(&self.l3) + 3.0;
        let yb = y4 + line_h(&self.l4) + 4.0;
        let bh = cv.line_h(&icon) + 6.0;
        let total = yb + bh;
        if cv.dry {
            return total;
        }
        // значок батареї 36x14
        let by = (top_h - 14.0) / 2.0;
        // той самий значок, що в картці батареї ноутбука: світла обводка 1,5 і «носик» справа
        cv.rect_line(0.75, by + 0.75, 33.0, 12.5, 2.5, hex("#E6EDF3"), 1.5);
        cv.rect4(33.75, by + 4.5, 2.5, 5.0, [0.0, 1.5, 1.5, 0.0], hex("#E6EDF3"));
        if let Some((lv, chg, _)) = self.fill {
            let col = if chg {
                "#47A8FF"
            } else if lv as i64 <= _env.cfg.i("batLow", 20) {
                "#FF5A4D"
            } else if lv as i64 <= _env.cfg.i("batWarn", 50) {
                "#FFB547"
            } else {
                "#47C97A"
            };
            // край заливки по цілих пікселях екрана, інакше дробовий піксель дає темну розмиту смужку
            let fw = ((28.0 * lv as f32 / 100.0) * cv.s).round().max(1.0) / cv.s;
            cv.rect(3.0, by + 3.0, fw, 8.0, 1.2, hex(col));
            if chg {
                let pts: Vec<(f32, f32)> = [(7.0, 0.0), (0.0, 9.0), (4.5, 9.0), (3.0, 16.0), (11.0, 6.0), (6.5, 6.0), (9.0, 0.0)].iter().map(|(x, y)| (14.0 + x * 8.0 / 11.0, by + 1.5 + y * 11.0 / 16.0)).collect();
                cv.poly_fill(&pts, hex("#FFFFFF"));
                cv.poly_line_closed(&pts, hex("#1B2733"), 0.8);
            }
        } else {
            cv.rect(3.0, by + 3.0, 1.0, 8.0, 1.2, hex("#47C97A"));
        }
        let sy = (top_h - st_h) / 2.0;
        cv.text(&tp, &self.pct, 44.0, sy, w - 44.0);
        cv.text(&tt, &self.txt, 44.0, sy + cv.line_h(&tp), w - 44.0);
        for (s, y) in [(&self.l2, y2), (&self.l3, y3), (&self.l4, y4)] {
            if !s.is_empty() {
                cv.text(&tl, s, 0.0, y, w);
            }
        }
        let mut btns: Vec<(&str, i32)> = vec![("\u{EA8F}", 1)];
        if self.scrcpy.is_some() {
            btns.push(("\u{E7F4}", 2));
        }
        let bw: Vec<f32> = btns.iter().map(|(g, _)| cv.width(&icon, g) + 14.0).collect();
        let mut x = (w - bw.iter().sum::<f32>()) / 2.0;
        for (i, (g, id)) in btns.iter().enumerate() {
            let hov = cv.hov(*id);
            if hov {
                cv.rect(x, yb, bw[i], bh, 0.0, hex("#22FFFFFF"));
            }
            let t = icon.clone().c(if hov { "#FFFFFF" } else { "#D5DEE7" });
            cv.text(&t, g, x + 7.0, yb + (bh - cv.line_h(&t)) / 2.0, bw[i]);
            cv.hit(x, yb, bw[i], bh, *id);
            x += bw[i];
        }
        total
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_open_ports() {
        let l: Vec<_> = (0..3).map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap()).collect();
        let mut want: Vec<u16> = l.iter().map(|l| l.local_addr().unwrap().port()).collect();
        want.sort_unstable();
        for p in &want {
            let got = open_ports("127.0.0.1", p.saturating_sub(150)..=p.saturating_add(150), 500);
            assert!(got.contains(p), "{p} не знайдено серед {got:?}");
            for g in got {
                assert!(test_port("127.0.0.1", g, 500), "{g} закритий");
            }
        }
        assert!(open_ports("не адреса", 1..=5, 100).is_empty());
    }

    /// Ручний замір повного перебору: SCAN_IP=192.168.x.y [SCAN_PORTS=1-400] cargo test scan_cost -- --ignored --nocapture
    #[test]
    #[ignore]
    fn scan_cost() {
        use windows::Win32::{Foundation::FILETIME, System::Threading::*};
        let ip = std::env::var("SCAN_IP").unwrap();
        let range = std::env::var("SCAN_PORTS").unwrap_or("30000-65535".into());
        let (from, to) = range.split_once('-').map(|(a, b)| (a.parse::<u32>().unwrap(), b.parse::<u32>().unwrap())).unwrap();
        let cpu = || unsafe {
            let (mut a, mut b, mut k, mut u) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
            GetProcessTimes(GetCurrentProcess(), &mut a, &mut b, &mut k, &mut u).unwrap();
            (k.dwLowDateTime as f64 + u.dwLowDateTime as f64) / 1e7
        };
        let (c, t) = (cpu(), Instant::now());
        let found: Vec<u16> = (from..to + 1).step_by(400).flat_map(|p| open_ports(&ip, p as u16..=(p + 399).min(to) as u16, 500)).collect();
        println!("{ip}: {found:?}, {:.1} с, процесор {:.2} с", t.elapsed().as_secs_f64(), cpu() - c);
    }
}
