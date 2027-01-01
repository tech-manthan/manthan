//! Windows access-control lists as SDDL text: the owner-only DACL Manthan sets, and the check
//! that a DACL grants access to nobody else. Plain string work, so it is compiled and tested on
//! every OS; `windows/` only converts between this text and the Win32 structures.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fmt::Write as _;

/// SYSTEM, which runs services and backups.
pub(crate) const SYSTEM: &str = "S-1-5-18";
/// BUILTIN\Administrators: like root on Unix, who can read a 0700 directory anyway.
pub(crate) const ADMINISTRATORS: &str = "S-1-5-32-544";

/// SDDL aliases (two letters) and the SIDs they stand for. Aliases that depend on the domain
/// (`DA`, `LA`, ...) are missing on purpose: an unknown alias counts as another user.
const ALIASES: [(&str, &str); 22] = [
    ("AN", "S-1-5-7"),
    ("AU", "S-1-5-11"),
    ("BA", ADMINISTRATORS),
    ("BG", "S-1-5-32-546"),
    ("BO", "S-1-5-32-551"),
    ("BU", "S-1-5-32-545"),
    ("CG", "S-1-3-1"),
    ("CO", "S-1-3-0"),
    ("IU", "S-1-5-4"),
    ("LS", "S-1-5-19"),
    ("NS", "S-1-5-20"),
    ("NU", "S-1-5-2"),
    ("OW", "S-1-3-4"),
    ("PS", "S-1-5-10"),
    ("PU", "S-1-5-32-547"),
    ("RC", "S-1-5-12"),
    ("RD", "S-1-5-32-555"),
    ("RU", "S-1-5-32-554"),
    ("SO", "S-1-5-32-549"),
    ("SU", "S-1-5-6"),
    ("SY", SYSTEM),
    ("WD", "S-1-1-0"),
];

/// The protected (not inherited) DACL of a private file or directory: full control for `user`,
/// SYSTEM and Administrators, nobody else. A directory's entries are inherited by what is
/// created in it.
pub(crate) fn private_dacl(user_sid: &str, dir: bool) -> String {
    let flags = if dir { "OICI" } else { "" };
    [user_sid, SYSTEM, ADMINISTRATORS]
        .iter()
        .fold(String::from("D:P"), |mut out, sid| {
            let _ = write!(out, "(A;{flags};FA;;;{sid})");
            out
        })
}

/// The protected DACL of a named pipe: full access for `user_sid` and nobody else, not even
/// SYSTEM or Administrators (they can still take ownership, as with any object).
pub(crate) fn user_only_dacl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;{user_sid})")
}

/// The SIDs that the allow entries of `dacl` (SDDL with a `D:` part) name, aliases resolved as
/// in [`others_with_access`] (an unknown alias is kept as written), each once. `None` when the
/// text has no DACL or an entry cannot be read, or the DACL is missing (everyone has access).
pub(crate) fn granted_sids(dacl: &str, os: &dyn Fn(&str) -> Option<String>) -> Option<Vec<String>> {
    let body = &dacl[dacl.find("D:")? + 2..];
    let flags_end = body.find('(').unwrap_or(body.len());
    if body[..flags_end].contains("NO_ACCESS_CONTROL") {
        return None;
    }
    let mut sids = Vec::new();
    let mut rest = &body[flags_end..];
    while let Some(open) = rest.find('(') {
        let close = rest[open..].find(')')?;
        let ace = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let fields: Vec<&str> = ace.split(';').collect();
        if fields.len() < 6 {
            return None;
        }
        let kind = fields[0];
        if kind.ends_with('D') || matches!(kind, "AU" | "AL" | "ML" | "OU" | "OL") {
            continue;
        }
        let sid = resolve(fields[5], os).unwrap_or_else(|| fields[5].to_owned());
        if !sids.contains(&sid) {
            sids.push(sid);
        }
    }
    Some(sids)
}

/// A DACL that lets everyone read, for tests that check the server tightens it again.
#[cfg(any(test, feature = "test-util"))]
pub(crate) fn loose_dacl(user_sid: &str) -> String {
    format!("D:(A;;FA;;;{user_sid})(A;;FR;;;WD)")
}

/// The SID an ACE names, with an alias resolved: from the table, else by `os` (Windows also knows
/// the machine-relative ones such as `LA`, the built-in Administrator account). `None` for an
/// alias neither knows.
fn resolve(sid: &str, os: &dyn Fn(&str) -> Option<String>) -> Option<String> {
    if sid.starts_with("S-") {
        return Some(sid.to_owned());
    }
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == sid)
        .map(|(_, s)| (*s).to_owned())
        .or_else(|| os(sid))
}

/// The SIDs other than `user`, SYSTEM and Administrators that `dacl` (SDDL with a `D:` part)
/// grants any access. Empty means owner-only. A missing DACL (`NO_ACCESS_CONTROL`) or text that
/// cannot be read is reported as `everyone`/`unreadable`, never as private.
pub(crate) fn others_with_access(
    dacl: &str,
    user_sid: &str,
    os: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let Some(start) = dacl.find("D:") else {
        return vec!["unreadable DACL".to_owned()];
    };
    let body = &dacl[start + 2..];
    // A DACL ends where the SACL part (`S:`) starts; ACE strings never contain `S:` themselves
    // outside parentheses.
    let flags_end = body.find('(').unwrap_or(body.len());
    if body[..flags_end].contains("NO_ACCESS_CONTROL") {
        return vec!["everyone (no DACL)".to_owned()];
    }
    let mut others = Vec::new();
    let mut rest = &body[flags_end..];
    while let Some(open) = rest.find('(') {
        let Some(close) = rest[open..].find(')') else {
            others.push("unreadable ACE".to_owned());
            break;
        };
        let ace = &rest[open + 1..open + close];
        rest = &rest[open + close + 1..];
        let fields: Vec<&str> = ace.split(';').collect();
        if fields.len() < 6 {
            others.push(format!("unreadable ACE ({ace})"));
            continue;
        }
        let (kind, flags, sid) = (fields[0], fields[1], fields[5]);
        // Deny entries take access away; audit and label entries belong in the SACL.
        if kind.ends_with('D') || matches!(kind, "AU" | "AL" | "ML" | "OU" | "OL") {
            continue;
        }
        let allowed = match resolve(sid, os).as_deref() {
            Some(resolved) => {
                resolved == user_sid || resolved == SYSTEM || resolved == ADMINISTRATORS
                    // CREATOR OWNER on an inherit-only entry becomes whoever creates a child:
                    // only those who may write here, and they are checked by the other entries.
                    || (resolved == "S-1-3-0" && flags.contains("IO"))
            }
            None => false,
        };
        if !allowed && !others.iter().any(|o| o == sid) {
            others.push(sid.to_owned());
        }
    }
    others
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "S-1-5-21-1-2-3-1001";
    const NONE: [&str; 0] = [];

    fn others(dacl: &str, user: &str) -> Vec<String> {
        others_with_access(dacl, user, &|alias| {
            (alias == "LA").then(|| format!("{ME}-500"))
        })
    }

    #[test]
    fn the_private_dacl_names_only_the_user_system_and_administrators() {
        let dir = private_dacl(ME, true);
        assert_eq!(
            dir,
            format!("D:P(A;OICI;FA;;;{ME})(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)")
        );
        assert_eq!(others(&dir, ME), NONE);
        assert_eq!(others(&private_dacl(ME, false), ME), NONE);
        assert_eq!(others(&private_dacl(ME, false), "S-1-5-21-9"), [ME]);
    }

    #[test]
    fn windows_output_with_aliases_is_understood() {
        // What Windows prints for a profile directory, and for a service account (LS).
        let profile = format!("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{ME})");
        assert_eq!(others(&profile, ME), NONE);
        let service = "D:P(A;OICI;FA;;;LS)(A;OICI;FA;;;SY)";
        assert_eq!(others(service, "S-1-5-19"), NONE);
        assert_eq!(others(service, ME), ["LS"]);
    }

    #[test]
    fn other_users_groups_and_missing_dacls_are_not_private() {
        let program_data = "D:AI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICIIO;GA;;;CO)\
                            (A;OICI;0x1200a9;;;BU)(A;CI;DCLCRPCR;;;BU)";
        assert_eq!(others(program_data, ME), ["BU"]);
        assert_eq!(others(&loose_dacl(ME), ME), ["WD"]);
        assert_eq!(others("D:NO_ACCESS_CONTROL", ME), ["everyone (no DACL)"]);
        assert_eq!(others("D:(A;;FA;;;DA)", ME), ["DA"], "unknown alias");
        assert_eq!(
            others("D:(A;;FA;;;LA)", &format!("{ME}-500")),
            NONE,
            "resolved by the OS"
        );
        assert_eq!(others("O:BA", ME), ["unreadable DACL"]);
        assert_eq!(others("D:(A;;FA", ME), ["unreadable ACE"]);
        // CREATOR OWNER on the object itself (not inherit-only) is not accepted.
        assert_eq!(others("D:(A;;FA;;;CO)", ME), ["CO"]);
    }

    #[test]
    fn deny_entries_and_empty_dacls_grant_nothing() {
        assert_eq!(others("D:P(D;;FA;;;WD)(A;;FA;;;SY)", ME), NONE);
        assert_eq!(others("D:P", ME), NONE);
        let with_sacl = format!("D:P(A;;FA;;;{ME})S:(AU;SA;FA;;;WD)");
        assert_eq!(others(&with_sacl, ME), NONE);
    }

    #[test]
    fn the_pipe_dacl_grants_the_user_alone() {
        let dacl = user_only_dacl(ME);
        assert_eq!(dacl, format!("D:P(A;;GA;;;{ME})"));
        let os = |_: &str| None;
        assert_eq!(granted_sids(&dacl, &os), Some(vec![ME.to_owned()]));
        // What Windows prints back after mapping the generic right.
        let printed = format!("D:P(A;;FA;;;{ME})(D;;FA;;;WD)");
        assert_eq!(granted_sids(&printed, &os), Some(vec![ME.to_owned()]));
        assert_eq!(
            granted_sids("D:(A;;FA;;;SY)(A;;FR;;;WD)(A;;FA;;;DA)", &os),
            Some(vec![
                "S-1-5-18".to_owned(),
                "S-1-1-0".to_owned(),
                "DA".to_owned()
            ])
        );
        assert_eq!(granted_sids("D:NO_ACCESS_CONTROL", &os), None);
        assert_eq!(granted_sids("O:BA", &os), None);
        assert_eq!(granted_sids("D:(A;;FA", &os), None);
        assert_eq!(granted_sids("D:P", &os), Some(vec![]));
    }
}
