# Sandbox escape suite

Attempts a sandboxed command must not get away with, and the work it must still be able to do.
One test binary (`main.rs`) with a module per OS; CI runs it on macOS, Linux and Windows with
`MANTHAN_SANDBOX_REQUIRE=1`, where an unavailable mechanism fails instead of skipping.

- `support.rs`: a temp project with `.git`, `.manthan`, a directory outside it and secrets in
  `deny_read`; running `sh -c` through `Sandbox::wrap`; a local HTTP server.
- `common_cases.rs` (Unix): allowed work; writes outside the project through a path, `..`, a
  symlink, a hard link, a rename, `touch`, `cp`, `rm`; read-only policies; denied paths read
  directly, through a symlink, `cd`, `..` or `cp`; the protected entries
  (`.manthan/settings*.json`, `.manthan/mcp*.json`, `.git/hooks`, `.git/config`) written, removed
  or swapped by renaming their directory; no network; a background process outliving its parent;
  signals to processes outside; `sudo`; the egress proxy (allowed host, refused host over HTTP and
  `CONNECT`, the refused log, a direct connection around the proxy, an update of the list).
- `macos.rs`: the common cases under Seatbelt, temp, a nested permissive `sandbox-exec` profile,
  full network, `git commit` inside the project, policies that are refused.
- `linux.rs`: the common cases under bubblewrap and under Landlock + seccomp (through the
  `manthan-sandbox-helper` test binary, which is what `manthan sandbox-exec` does), new
  namespaces, mounts, `/proc/self/root`, the proxy through bubblewrap's socket bridge and through
  Landlock's TCP rules (Linux 6.7 and later). Landlock cannot keep protected entries read-only
  inside a writable root; that case runs under bubblewrap only.
- `windows.rs`: AppContainer writes inside and outside the project, unreadable files outside the
  grants, and the proxy policy reported unavailable.
