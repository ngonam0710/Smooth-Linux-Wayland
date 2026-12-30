//! Linux `/proc` & `statvfs` system metrics: CPU, RAM, mounted disks, network throughput, and top processes.
use std::collections::{HashMap, HashSet};
use std::ffi::CString;
use std::time::Instant;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Disk {
    pub letter: char,
    pub label: String,
    pub free: u64,
    pub total: u64,
    pub busy: f32,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Stats {
    pub cpu: f32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub disks: Vec<Disk>,
    pub down: f64,
    pub up: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub exe: String,
    pub cpu: f32,
    pub memory: u64,
}

#[derive(Default)]
pub struct Sampler {
    cpu_prev: Option<(u64, u64)>,
    net_prev: Option<(u64, u64, Instant)>,
    disk_io_prev: HashMap<String, (u64, Instant)>,
    proc_prev: HashMap<u32, u64>,
    proc_total_prev: Option<u64>,
}

impl Sampler {
    pub fn sample(&mut self, want_disks: bool, want_disk_activity: bool) -> Stats {
        let (cpu, _) = self.read_cpu();
        let (mem_used, mem_total) = read_mem();
        let (down, up) = self.read_net();
        let disks = if want_disks {
            self.read_disks(want_disk_activity)
        } else {
            Vec::new()
        };
        Stats { cpu, mem_used, mem_total, disks, down, up }
    }

    pub fn clear_top(&mut self) {
        self.proc_prev.clear();
        self.proc_total_prev = None;
    }

    pub fn top(&mut self, max: usize, by_memory: bool) -> Vec<Process> {
        let (_, total_jiffies) = read_cpu_raw().unwrap_or((0, 1));
        let dt_total = self.proc_total_prev.map(|p| total_jiffies.saturating_sub(p)).unwrap_or(0).max(1);
        self.proc_total_prev = Some(total_jiffies);

        let page_size = unsafe { libc::sysconf(libc::_SC_PAGESIZE).max(4096) as u64 };
        let mut next_prev = HashMap::new();
        let mut by_exe: HashMap<String, (f32, u64)> = HashMap::new();

        if let Ok(entries) = std::fs::read_dir("/proc") {
            for e in entries.flatten() {
                let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
                let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { continue };
                let Some((lparen, rparen)) = stat.find('(').zip(stat.rfind(')')) else { continue };
                if rparen <= lparen {
                    continue;
                }
                let comm = &stat[lparen + 1..rparen];
                let rest: Vec<&str> = stat[rparen + 2..].split_whitespace().collect();
                if rest.len() < 22 {
                    continue;
                }
                let utime: u64 = rest[11].parse().unwrap_or(0);
                let stime: u64 = rest[12].parse().unwrap_or(0);
                let ticks = utime + stime;
                next_prev.insert(pid, ticks);
                let cpu = self
                    .proc_prev
                    .get(&pid)
                    .map(|prev| (ticks.saturating_sub(*prev) as f32 / dt_total as f32).clamp(0.0, 1.0))
                    .unwrap_or(0.0);

                let rss_pages: u64 = std::fs::read_to_string(format!("/proc/{pid}/statm"))
                    .ok()
                    .and_then(|m| m.split_whitespace().nth(1)?.parse().ok())
                    .unwrap_or(0);
                let mem = rss_pages * page_size;
                if mem == 0 && cpu <= 0.0 {
                    continue;
                }
                let exe = std::fs::read_link(format!("/proc/{pid}/exe"))
                    .ok()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_else(|| comm.to_string());
                let entry = by_exe.entry(exe).or_insert((0.0, 0));
                entry.0 += cpu;
                entry.1 += mem;
            }
        }
        self.proc_prev = next_prev;

        let mut list: Vec<Process> = by_exe
            .into_iter()
            .map(|(exe, (cpu, memory))| Process { exe, cpu, memory })
            .collect();
        if by_memory {
            list.sort_by(|a, b| b.memory.cmp(&a.memory));
        } else {
            list.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then_with(|| b.memory.cmp(&a.memory)));
        }
        list.truncate(max);
        list
    }

    fn read_cpu(&mut self) -> (f32, u64) {
        let Some((idle, total)) = read_cpu_raw() else { return (0.0, 0) };
        let load = match self.cpu_prev {
            Some((pi, pt)) if total > pt => {
                let dt = (total - pt) as f32;
                let di = (idle.saturating_sub(pi)) as f32;
                ((dt - di) / dt).clamp(0.0, 1.0)
            }
            _ => 0.0,
        };
        self.cpu_prev = Some((idle, total));
        (load, total)
    }

    fn read_net(&mut self) -> (f64, f64) {
        let Ok(s) = std::fs::read_to_string("/proc/net/dev") else { return (0.0, 0.0) };
        let mut rx_sum = 0u64;
        let mut tx_sum = 0u64;
        for line in s.lines().skip(2) {
            let Some((iface, data)) = line.split_once(':') else { continue };
            let iface = iface.trim();
            if iface == "lo" || iface.starts_with("docker") || iface.starts_with("veth") || iface.starts_with("virbr") {
                continue;
            }
            let nums: Vec<u64> = data.split_whitespace().filter_map(|t| t.parse().ok()).collect();
            if nums.len() >= 9 {
                rx_sum = rx_sum.saturating_add(nums[0]);
                tx_sum = tx_sum.saturating_add(nums[8]);
            }
        }
        let now = Instant::now();
        let out = match self.net_prev {
            Some((prx, ptx, at)) => {
                let dt = now.saturating_duration_since(at).as_secs_f64().max(0.05);
                (
                    rx_sum.saturating_sub(prx) as f64 / dt,
                    tx_sum.saturating_sub(ptx) as f64 / dt,
                )
            }
            None => (0.0, 0.0),
        };
        self.net_prev = Some((rx_sum, tx_sum, now));
        out
    }

    fn read_disks(&mut self, with_activity: bool) -> Vec<Disk> {
        let io_ms = if with_activity { read_diskstats() } else { HashMap::new() };
        let now = Instant::now();
        let mut list = list_mounted_disks();
        for d in &mut list {
            if with_activity {
                // Match against diskstats key stored before formatting label
                if let Some((dev, label)) = d.label.split_once('\0') {
                    let dev = dev.to_string();
                    d.label = label.to_string();
                    if let Some(&ms) = io_ms.get(&dev) {
                        if let Some(&(prev_ms, prev_at)) = self.disk_io_prev.get(&dev) {
                            let dt_ms = (now.saturating_duration_since(prev_at).as_secs_f32() * 1000.0).max(1.0);
                            d.busy = ((ms.saturating_sub(prev_ms)) as f32 / dt_ms).clamp(0.0, 1.0);
                        }
                        self.disk_io_prev.insert(dev, (ms, now));
                    }
                }
            } else if let Some((_, label)) = d.label.split_once('\0') {
                d.label = label.to_string();
            }
        }
        list
    }
}

pub fn disks() -> Vec<Disk> {
    let mut v = list_mounted_disks();
    for d in &mut v {
        if let Some((_, label)) = d.label.split_once('\0') {
            d.label = label.to_string();
        }
    }
    v
}

fn read_cpu_raw() -> Option<(u64, u64)> {
    let s = std::fs::read_to_string("/proc/stat").ok()?;
    let line = s.lines().find(|l| l.starts_with("cpu "))?;
    let nums: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
    if nums.len() < 4 {
        return None;
    }
    let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
    let total: u64 = nums.iter().sum();
    Some((idle, total))
}

fn read_mem() -> (u64, u64) {
    let Ok(s) = std::fs::read_to_string("/proc/meminfo") else { return (0, 0) };
    let mut total_kb = 0u64;
    let mut avail_kb = 0u64;
    for line in s.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            avail_kb = rest.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0);
        }
    }
    let total = total_kb * 1024;
    let used = total_kb.saturating_sub(avail_kb) * 1024;
    (used, total)
}

fn read_diskstats() -> HashMap<String, u64> {
    let mut out = HashMap::new();
    let Ok(s) = std::fs::read_to_string("/proc/diskstats") else { return out };
    for line in s.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 13 {
            let name = cols[2].to_string();
            let io_ticks_ms: u64 = cols[12].parse().unwrap_or(0);
            out.insert(name, io_ticks_ms);
        }
    }
    out
}

fn list_mounted_disks() -> Vec<Disk> {
    let Ok(mounts) = std::fs::read_to_string("/proc/mounts") else { return Vec::new() };
    let mut seen_devs = HashSet::new();
    let mut out = Vec::new();
    let letters = ['/', 'H', 'D', 'E', 'F', 'G'];

    for line in mounts.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 3 {
            continue;
        }
        let (dev, mnt, fstype) = (cols[0], cols[1], cols[2]);
        if !dev.starts_with("/dev/") || dev.starts_with("/dev/loop") {
            continue;
        }
        if matches!(fstype, "squashfs" | "tmpfs" | "devtmpfs" | "overlay" | "efivarfs") {
            continue;
        }
        if mnt.starts_with("/boot")
            || mnt.starts_with("/snap")
            || mnt.starts_with("/run")
            || mnt.starts_with("/etc")
            || mnt.starts_with("/var")
            || mnt.starts_with("/usr")
            || mnt.starts_with("/proc")
            || mnt.starts_with("/sys")
        {
            continue;
        }
        if !seen_devs.insert(dev.to_string()) {
            continue;
        }
        let Ok(c_mnt) = CString::new(mnt) else { continue };
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(c_mnt.as_ptr(), &mut st) } != 0 {
            continue;
        }
        let bsize = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
        let total = st.f_blocks * bsize;
        let free = st.f_bavail * bsize;
        if total < 512 * 1024 * 1024 {
            continue;
        }
        let dev_short = dev.trim_start_matches("/dev/");
        let label = if mnt == "/" {
            "Pop!_OS".to_string()
        } else {
            mnt.rsplit('/').next().unwrap_or(mnt).to_string()
        };
        let letter = if mnt == "/" {
            '/'
        } else {
            letters.get(out.len().min(letters.len() - 1)).copied().unwrap_or('D')
        };
        out.push(Disk {
            letter,
            label: format!("{dev_short}\0{label}"),
            free,
            total,
            busy: 0.0,
        });
    }
    out
}
