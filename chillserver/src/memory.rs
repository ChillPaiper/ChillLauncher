use serde::Serialize;

#[derive(Debug, Default, Serialize, Clone)]
pub struct Memory {
    pub available_mib: Option<u64>,
    pub swap_free_mib: Option<u64>,
    pub swap_total_mib: Option<u64>,
    pub zram_active: Option<bool>,
    pub cgroup_headroom_mib: Option<u64>,
}
impl Memory {
    pub fn warning(&self, heap: u32) -> Option<String> {
        let available = match (self.available_mib, self.cgroup_headroom_mib) {
            (Some(a), Some(c)) => a.min(c),
            (Some(a), _) => a,
            (_, Some(c)) => c,
            _ => {
                return Some(
                    "Не удалось измерить доступную память. Проверь нагрузку перед стартом.".into(),
                )
            }
        };
        let estimate = heap as u64 + 512;
        (available<estimate).then(||format!("Доступно {available} МиБ. Куча {heap} МиБ плюс ориентировочно 512 МиБ для JVM могут не поместиться. Подкачка не заменяет ОЗУ."))
    }
}
#[cfg(any(test, target_os = "linux"))]
pub fn parse(mem: &str, swaps: Option<&str>) -> Memory {
    let read = |key: &str| {
        mem.lines()
            .filter_map(|s| s.split_once(':'))
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.split_whitespace().next()?.parse::<u64>().ok())
            .map(|n| n / 1024)
    };
    Memory {
        available_mib: read("MemAvailable"),
        swap_free_mib: read("SwapFree"),
        swap_total_mib: read("SwapTotal"),
        zram_active: swaps.map(|s| s.lines().any(|line| line.starts_with("/dev/zram"))),
        cgroup_headroom_mib: None,
    }
}
#[cfg(target_os = "linux")]
pub fn read() -> Memory {
    use std::{fs::read_to_string, path::Path};
    let mut m = parse(
        &read_to_string("/proc/meminfo").unwrap_or_default(),
        read_to_string("/proc/swaps").ok().as_deref(),
    );
    if let Ok(cgroup) = read_to_string("/proc/self/cgroup") {
        if let Some(rel) = cgroup
            .lines()
            .find_map(|s| s.strip_prefix("0::/"))
            .filter(|s| !s.contains(".."))
        {
            let base = Path::new("/sys/fs/cgroup");
            let here = base.join(rel);
            for p in here.ancestors().take_while(|p| p.starts_with(base)) {
                let num = |n: &str| read_to_string(p.join(n)).ok()?.trim().parse::<u64>().ok();
                if let (Some(limit), Some(used)) = (num("memory.max"), num("memory.current")) {
                    let remaining = limit.saturating_sub(used) / (1024 * 1024);
                    m.cgroup_headroom_mib =
                        Some(m.cgroup_headroom_mib.unwrap_or(u64::MAX).min(remaining));
                }
            }
        }
    }
    m
}
#[cfg(windows)]
pub fn read() -> Memory {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: буфер выделен на стеке, длина заполнена по контракту Win32.
    let mut state = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    let ok = unsafe { GlobalMemoryStatusEx(&mut state) } != 0;
    Memory {
        available_mib: ok.then_some(state.ullAvailPhys / (1024 * 1024)),
        ..Memory::default()
    }
}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn read() -> Memory {
    Memory::default()
}
#[cfg(test)]
mod tests {
    #[test]
    fn no_swap_double_count() {
        let m = super::parse(
            "MemAvailable: 2150400 kB\nSwapFree: 4194304 kB\nSwapTotal: 4194304 kB",
            Some("/dev/zram0 partition"),
        );
        assert_eq!(m.zram_active, Some(true));
        assert_eq!(m.available_mib, Some(2100));
        assert_eq!(m.swap_free_mib, Some(4096));
        assert!(m.warning(1536).is_none());
        assert!(m.warning(2048).is_some());
    }
}
