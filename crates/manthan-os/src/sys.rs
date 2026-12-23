//! Facts about the machine.

/// Physical memory in bytes, where this OS tells it without a privileged call or a subprocess:
/// `/proc/meminfo` on Linux, `GlobalMemoryStatusEx` on Windows. `None` elsewhere (macOS asks
/// `sysctl`, which the caller runs with a timeout).
pub fn total_memory() -> Option<u64> {
    #[cfg(windows)]
    {
        crate::windows::total_memory()
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        meminfo_total(&text)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        None
    }
}

/// `MemTotal:` of `/proc/meminfo`, in bytes.
#[cfg_attr(not(any(test, target_os = "linux")), allow(dead_code))]
fn meminfo_total(text: &str) -> Option<u64> {
    let line = text.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kib.saturating_mul(1024))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meminfo_is_read() {
        let text = "MemTotal:       16318908 kB\nMemFree:  1 kB\n";
        assert_eq!(meminfo_total(text), Some(16_318_908 * 1024));
        assert_eq!(meminfo_total("nothing"), None);
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    fn this_machine_has_memory() {
        assert!(total_memory().is_some_and(|b| b > 0));
    }
}
