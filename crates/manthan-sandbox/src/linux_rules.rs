//! What the Linux helper applies, as plain data so it is tested on every OS: the system calls
//! the seccomp filter refuses, and how "read everywhere except these paths" becomes Landlock's
//! allow-only rules.

use std::path::{Path, PathBuf};

/// CPU architecture of the syscall numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    /// x86-64.
    X86_64,
    /// 64-bit Arm (the generic syscall table).
    Aarch64,
}

/// How the network is limited.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeccompNetwork {
    /// No IP sockets at all.
    None,
    /// TCP only (Landlock then limits it to the proxy port); no UDP, no raw sockets.
    TcpOnly,
    /// No socket limits.
    Full,
}

/// One argument check: `arg[index] & mask == value` (`mask` all ones for plain equality), or
/// `arg[index] != value` when `not_equal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArgCheck {
    /// Argument index (0-based).
    pub index: u8,
    /// Bits compared.
    pub mask: u64,
    /// Expected value.
    pub value: u64,
    /// Compare with "not equal" instead.
    pub not_equal: bool,
}

impl ArgCheck {
    const fn eq(index: u8, value: u64) -> Self {
        Self {
            index,
            mask: u64::MAX,
            value,
            not_equal: false,
        }
    }

    const fn ne(index: u8, value: u64) -> Self {
        Self {
            index,
            mask: u64::MAX,
            value,
            not_equal: true,
        }
    }

    const fn bits(index: u8, mask: u64) -> Self {
        Self {
            index,
            mask,
            value: mask,
            not_equal: false,
        }
    }

    const fn masked(index: u8, mask: u64, value: u64) -> Self {
        Self {
            index,
            mask,
            value,
            not_equal: false,
        }
    }
}

/// A refused system call: always (no rules), or when any rule matches (all checks of a rule).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// Name, for messages and tests.
    pub name: &'static str,
    /// Number on the architecture.
    pub nr: i64,
    /// Rules; empty means every call.
    pub rules: Vec<Vec<ArgCheck>>,
}

const AF_UNIX: u64 = 1;
const AF_INET: u64 = 2;
const AF_INET6: u64 = 10;
const SOCK_TYPE_MASK: u64 = 0xf;
const SOCK_DGRAM: u64 = 2;
const SOCK_RAW: u64 = 3;
const SOCK_PACKET: u64 = 10;
/// `CLONE_NEW*` flags: mount, cgroup, UTS, IPC, user, PID, network namespaces.
const CLONE_NEW_FLAGS: [u64; 7] = [
    0x0002_0000,
    0x0200_0000,
    0x0400_0000,
    0x0800_0000,
    0x1000_0000,
    0x2000_0000,
    0x4000_0000,
];

/// `(name, x86_64, aarch64)` of every call refused outright: tracing other processes, mounts
/// and namespaces, kernel keys, BPF, modules, reboot and swap, `io_uring` (whose file operations
/// would need their own checks), `userfaultfd`, file handles (which open files by inode,
/// around path rules) and the new mount API.
const ALWAYS: &[(&str, i64, i64)] = &[
    ("ptrace", 101, 117),
    ("process_vm_readv", 310, 270),
    ("process_vm_writev", 311, 271),
    ("mount", 165, 40),
    ("umount2", 166, 39),
    ("pivot_root", 155, 41),
    ("chroot", 161, 51),
    ("unshare", 272, 97),
    ("setns", 308, 268),
    ("keyctl", 250, 219),
    ("add_key", 248, 217),
    ("request_key", 249, 218),
    ("bpf", 321, 280),
    ("perf_event_open", 298, 241),
    ("init_module", 175, 105),
    ("finit_module", 313, 273),
    ("delete_module", 176, 106),
    ("kexec_load", 246, 104),
    ("kexec_file_load", 320, 294),
    ("reboot", 169, 142),
    ("swapon", 167, 224),
    ("swapoff", 168, 225),
    ("io_uring_setup", 425, 425),
    ("io_uring_enter", 426, 426),
    ("io_uring_register", 427, 427),
    ("userfaultfd", 323, 282),
    ("name_to_handle_at", 303, 264),
    ("open_by_handle_at", 304, 265),
    ("open_tree", 428, 428),
    ("move_mount", 429, 429),
    ("fsopen", 430, 430),
    ("fsconfig", 431, 431),
    ("fsmount", 432, 432),
    ("fspick", 433, 433),
    ("mount_setattr", 442, 442),
];

/// `clone3` gets `ENOSYS` (its flags are behind a pointer the filter cannot read), so the C
/// library falls back to `clone`, whose flags the filter checks.
pub const CLONE3: i64 = 435;

fn nr(arch: Arch, x86: i64, arm: i64) -> i64 {
    match arch {
        Arch::X86_64 => x86,
        Arch::Aarch64 => arm,
    }
}

/// The calls refused with `EPERM`.
#[must_use]
pub fn refusals(arch: Arch, network: SeccompNetwork) -> Vec<Refusal> {
    let mut out: Vec<Refusal> = ALWAYS
        .iter()
        .map(|&(name, x, a)| Refusal {
            name,
            nr: nr(arch, x, a),
            rules: Vec::new(),
        })
        .collect();
    out.push(Refusal {
        name: "clone",
        nr: nr(arch, 56, 220),
        rules: CLONE_NEW_FLAGS
            .iter()
            .map(|&f| vec![ArgCheck::bits(0, f)])
            .collect(),
    });
    let mut socket_rules = vec![
        // Raw and packet sockets, any family.
        vec![ArgCheck::masked(1, SOCK_TYPE_MASK, SOCK_RAW)],
        vec![ArgCheck::masked(1, SOCK_TYPE_MASK, SOCK_PACKET)],
    ];
    match network {
        SeccompNetwork::Full => socket_rules.clear(),
        SeccompNetwork::TcpOnly => {
            socket_rules.push(vec![
                ArgCheck::ne(0, AF_UNIX),
                ArgCheck::ne(0, AF_INET),
                ArgCheck::ne(0, AF_INET6),
            ]);
            for fam in [AF_INET, AF_INET6] {
                socket_rules.push(vec![
                    ArgCheck::eq(0, fam),
                    ArgCheck::masked(1, SOCK_TYPE_MASK, SOCK_DGRAM),
                ]);
            }
        }
        SeccompNetwork::None => {
            socket_rules.push(vec![ArgCheck::ne(0, AF_UNIX)]);
        }
    }
    if !socket_rules.is_empty() {
        out.push(Refusal {
            name: "socket",
            nr: nr(arch, 41, 198),
            rules: socket_rules,
        });
    }
    out
}

/// Landlock read grants for "everything except `deny`": directories that get full read
/// rights below them, and the ancestors of denied paths, which may only be listed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReadGrants {
    /// Full read (files, directories, execute) beneath each.
    pub full: Vec<PathBuf>,
    /// Listing only (the directory and everything below it may be listed, files below not
    /// read unless also in `full`).
    pub list_only: Vec<PathBuf>,
}

/// Expands "read everything except `deny`" from `/` by listing the ancestors of each denied
/// path (`list` returns a directory's entries as full paths). A denied path that does not
/// exist changes nothing.
pub fn read_grants<F>(deny: &[PathBuf], list: F) -> ReadGrants
where
    F: Fn(&Path) -> Vec<PathBuf>,
{
    let deny: Vec<PathBuf> = deny
        .iter()
        .filter(|d| d.is_absolute() && d.parent().is_some())
        .cloned()
        .collect();
    let mut out = ReadGrants::default();
    if deny.is_empty() {
        out.full.push(PathBuf::from("/"));
        return out;
    }
    expand(Path::new("/"), &deny, &list, &mut out);
    out
}

fn expand<F>(dir: &Path, deny: &[PathBuf], list: &F, out: &mut ReadGrants)
where
    F: Fn(&Path) -> Vec<PathBuf>,
{
    out.list_only.push(dir.to_path_buf());
    for child in list(dir) {
        if deny.iter().any(|d| d == &child) {
            continue;
        }
        if deny.iter().any(|d| d.starts_with(&child)) {
            expand(&child, deny, list, out);
        } else {
            out.full.push(child);
        }
    }
}

/// Directory entries of `dir` as full paths, sorted (errors give none).
#[must_use]
pub fn list_dir(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    v.sort();
    v
}

/// `(major, minor)` of a kernel release string such as `6.8.0-45-generic`.
#[must_use]
pub fn kernel_version(release: &str) -> Option<(u32, u32)> {
    let mut parts = release.trim().split(|c: char| !c.is_ascii_digit());
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

/// Landlock's first version came with Linux 5.13.
pub const LANDLOCK_MIN_KERNEL: (u32, u32) = (5, 13);

// Linux rules use Unix paths; they never run on Windows.
#[cfg(all(test, unix))]
mod tests {
    #[test]
    fn kernel_versions() {
        assert_eq!(kernel_version("6.8.0-45-generic"), Some((6, 8)));
        assert_eq!(kernel_version("5.4.0\n"), Some((5, 4)));
        assert_eq!(kernel_version("5"), None);
        assert_eq!(kernel_version("x"), None);
        assert!(kernel_version("5.10.1").unwrap() < LANDLOCK_MIN_KERNEL);
        assert!(kernel_version("5.13.0").unwrap() >= LANDLOCK_MIN_KERNEL);
    }

    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn syscall_numbers_are_distinct_per_arch() {
        for arch in [Arch::X86_64, Arch::Aarch64] {
            let r = refusals(arch, SeccompNetwork::None);
            let mut nrs: Vec<i64> = r.iter().map(|x| x.nr).collect();
            nrs.sort_unstable();
            nrs.dedup();
            assert_eq!(nrs.len(), r.len(), "{arch:?}");
            assert!(!nrs.contains(&CLONE3));
        }
        let x = refusals(Arch::X86_64, SeccompNetwork::Full);
        assert_eq!(x.iter().find(|r| r.name == "ptrace").unwrap().nr, 101);
        let a = refusals(Arch::Aarch64, SeccompNetwork::Full);
        assert_eq!(a.iter().find(|r| r.name == "ptrace").unwrap().nr, 117);
        assert!(a.iter().all(|r| r.name != "socket"));
    }

    #[test]
    fn socket_rules_follow_the_network() {
        let socket = |n| {
            refusals(Arch::X86_64, n)
                .into_iter()
                .find(|r| r.name == "socket")
                .unwrap()
        };
        let none = socket(SeccompNetwork::None);
        assert!(none.rules.contains(&vec![ArgCheck::ne(0, AF_UNIX)]));
        let tcp = socket(SeccompNetwork::TcpOnly);
        assert_eq!(tcp.rules.len(), 5);
        assert!(tcp.rules.contains(&vec![
            ArgCheck::eq(0, AF_INET),
            ArgCheck::masked(1, 0xf, SOCK_DGRAM)
        ]));
        let clone = refusals(Arch::X86_64, SeccompNetwork::Full)
            .into_iter()
            .find(|r| r.name == "clone")
            .unwrap();
        assert_eq!(clone.rules.len(), 7);
        assert!(clone.rules.contains(&vec![ArgCheck::bits(0, 0x1000_0000)]));
    }

    #[test]
    fn read_grants_skip_only_the_denied_paths() {
        let tree = |p: &Path| -> Vec<PathBuf> {
            let names: &[&str] = match p.to_str().unwrap() {
                "/" => &["/etc", "/home", "/usr"],
                "/home" => &["/home/dev", "/home/other"],
                "/home/dev" => &["/home/dev/.ssh", "/home/dev/code", "/home/dev/.aws"],
                _ => &[],
            };
            names.iter().map(PathBuf::from).collect()
        };
        let g = read_grants(
            &[
                PathBuf::from("/home/dev/.ssh"),
                PathBuf::from("/home/dev/.aws"),
                PathBuf::from("/nonexistent/x"),
                PathBuf::from("relative"),
            ],
            tree,
        );
        assert_eq!(
            g.full,
            ["/etc", "/home/dev/code", "/home/other", "/usr"]
                .iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(
            g.list_only,
            ["/", "/home", "/home/dev"]
                .iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>()
        );
        assert_eq!(read_grants(&[], tree).full, vec![PathBuf::from("/")]);
    }

    #[test]
    fn read_grants_on_a_real_tree() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::create_dir_all(root.join("a/secret")).unwrap();
        std::fs::write(root.join("a/ok.txt"), "").unwrap();
        let g = read_grants(&[root.join("a/secret")], list_dir);
        assert!(g.full.contains(&root.join("a/ok.txt")));
        assert!(!g.full.iter().any(|p| p.starts_with(root.join("a/secret"))));
        assert!(g.list_only.contains(&root.join("a")));
    }
}
