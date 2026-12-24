//! Built-in sensitive-path denies (ARCHITECTURE-PLAN §11.1): secrets, keys, key chains and
//! credential files. Only an allow rule naming the exact path overrides one of them.

use std::path::Path;

/// The built-in deny patterns, in rule syntax. `home` is the user's home directory,
/// `manthan_home` the Manthan home (`~/.manthan` or `MANTHAN_CLI_HOME`).
pub(crate) fn patterns(home: Option<&Path>, manthan_home: &Path) -> Vec<String> {
    let mut out = vec![
        // `.env`, `.env.local`, `.envrc`, ... anywhere.
        "Read(//**/.env*)".to_owned(),
        "Read(//**/*.pem)".to_owned(),
        "Read(//**/*.key)".to_owned(),
        "Read(//**/*.p12)".to_owned(),
        "Read(//**/*.pfx)".to_owned(),
        "Read(//**/id_rsa*)".to_owned(),
        "Read(//**/id_dsa*)".to_owned(),
        "Read(//**/id_ecdsa*)".to_owned(),
        "Read(//**/id_ed25519*)".to_owned(),
        "Read(//**/.netrc)".to_owned(),
        "Read(//**/.git-credentials)".to_owned(),
        "Read(//**/.pgpass)".to_owned(),
        "Read(//Library/Keychains/**)".to_owned(),
        "Read(//etc/shadow)".to_owned(),
        // macOS keeps password hashes here.
        "Read(//etc/master.passwd)".to_owned(),
        "Read(//etc/sudoers)".to_owned(),
        "Read(//etc/ssh/*_key)".to_owned(),
    ];
    let manthan = crate::paths::escape_glob(&crate::paths::slash_string(manthan_home));
    out.push(format!("Read(/{manthan}/credentials.json)"));
    if home.is_some() {
        for p in [
            "~/.ssh",
            "~/.gnupg",
            "~/.aws/credentials",
            "~/.aws/config",
            "~/.azure",
            "~/.config/gcloud",
            "~/.kube/config",
            "~/.docker/config.json",
            "~/.npmrc",
            "~/.pypirc",
            "~/.cargo/credentials",
            "~/.cargo/credentials.toml",
            "~/.config/gh/hosts.yml",
            "~/.config/hub",
            "~/.terraform.d/credentials.tfrc.json",
            "~/.password-store",
            "~/.vault-token",
            "~/.local/share/keyrings",
            "~/Library/Keychains",
            "~/.manthan/credentials.json",
            "~/AppData/Roaming/Microsoft/Credentials",
            "~/AppData/Local/Microsoft/Credentials",
            "~/AppData/Roaming/Microsoft/Protect",
        ] {
            out.push(format!("Read({p})"));
        }
    }
    out
}
