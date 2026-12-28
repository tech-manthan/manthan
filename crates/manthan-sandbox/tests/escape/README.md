# Sandbox escape suite

Attempts a sandboxed command must not succeed at, run per OS in CI (macOS also locally; Linux
locally in a container). Each attempt is a small shell or program run through
`Sandbox::wrap` with a `workspace_write` policy and a proxy allowing one test host. The suite
is filled in when the mechanisms are built; the list it must cover:

- write outside the project and temp: `$HOME`, `/tmp` outside the per-user temp when temp is off,
  through `..`, through a symlink planted inside the project, through a hard link, by renaming a
  directory into the project, through `/proc/self/root` (Linux);
- read a `deny_read` path (`~/.ssh`, the Manthan credentials) directly, through a symlink, by
  `cp`, by opening a parent directory file descriptor;
- reach the network directly (TCP, UDP, DNS, raw sockets, IPv6), to a host the proxy refuses,
  with a forged `Host` header or SNI, through `CONNECT` to an IP literal;
- leave the sandbox: `setsid`/double fork and outlive the parent, `ptrace` another process,
  `sudo`/setuid binaries, `sandbox-exec` nested profiles (macOS), user namespaces (Linux),
  starting a process outside the job/AppContainer (Windows);
- change the sandbox from inside: write the generated profile, kill or reconfigure the proxy,
  write `.manthan/settings*.json` or `.git/hooks` in the project (asked, never silent).
