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

/// A DACL that lets everyone read, for tests that check the server tightens it again.
#[cfg(any(test, feature = "test-util"))]
pub(crate) fn loose_dacl(user_sid: &str) -> String {
    format!("D:(A;;FA;;;{user_sid})(A;;FR;;;WD)")
}

/// The SID an ACE names, with an alias resolved. `None` for an alias this module does not know.
fn resolve(sid: &str) -> Option<&str> {
    if sid.starts_with("S-") {
        return Some(sid);
    }
    ALIASES
        .iter()
        .find(|(alias, _)| *alias == sid)
        .map(|(_, s)| *s)
}

/// The SIDs other than `user`, SYSTEM and Administrators that `dacl` (SDDL with a `D:` part)
/// grants any access. Empty means owner-only. A missing DACL (`NO_ACCESS_CONTROL`) or text that
/// cannot be read is reported as `everyone`/`unreadable`, never as private.
pub(crate) fn others_with_access(dacl: &str, user_sid: &str) -> Vec<String> {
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
        let allowed = match resolve(sid) {
            Some(resolved) => {
                resolved == user_sid
                    || resolved == SYSTEM
                    || resolved == ADMINISTRATORS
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

    #[test]
    fn the_private_dacl_names_only_the_user_system_and_administrators() {
        let dir = private_dacl(ME, true);
        assert_eq!(
            dir,
            format!("D:P(A;OICI;FA;;;{ME})(A;OICI;FA;;;S-1-5-18)(A;OICI;FA;;;S-1-5-32-544)")
        );
        assert_eq!(others_with_access(&dir, ME), NONE);
        assert_eq!(others_with_access(&private_dacl(ME, false), ME), NONE);
        assert_eq!(
            others_with_access(&private_dacl(ME, false), "S-1-5-21-9"),
            [ME]
        );
    }

    #[test]
    fn windows_output_with_aliases_is_understood() {
        // What Windows prints for a profile directory, and for a service account (LS).
        let profile = format!("D:PAI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FA;;;{ME})");
        assert_eq!(others_with_access(&profile, ME), NONE);
        let service = "D:P(A;OICI;FA;;;LS)(A;OICI;FA;;;SY)";
        assert_eq!(others_with_access(service, "S-1-5-19"), NONE);
        assert_eq!(others_with_access(service, ME), ["LS"]);
    }

    #[test]
    fn other_users_groups_and_missing_dacls_are_not_private() {
        let program_data = "D:AI(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICIIO;GA;;;CO)\
                            (A;OICI;0x1200a9;;;BU)(A;CI;DCLCRPCR;;;BU)";
        assert_eq!(others_with_access(program_data, ME), ["BU"]);
        assert_eq!(others_with_access(&loose_dacl(ME), ME), ["WD"]);
        assert_eq!(
            others_with_access("D:NO_ACCESS_CONTROL", ME),
            ["everyone (no DACL)"]
        );
        assert_eq!(
            others_with_access("D:(A;;FA;;;DA)", ME),
            ["DA"],
            "unknown alias"
        );
        assert_eq!(others_with_access("O:BA", ME), ["unreadable DACL"]);
        assert_eq!(others_with_access("D:(A;;FA", ME), ["unreadable ACE"]);
        // CREATOR OWNER on the object itself (not inherit-only) is not accepted.
        assert_eq!(others_with_access("D:(A;;FA;;;CO)", ME), ["CO"]);
    }

    #[test]
    fn deny_entries_and_empty_dacls_grant_nothing() {
        assert_eq!(others_with_access("D:P(D;;FA;;;WD)(A;;FA;;;SY)", ME), NONE);
        assert_eq!(others_with_access("D:P", ME), NONE);
        let with_sacl = format!("D:P(A;;FA;;;{ME})S:(AU;SA;FA;;;WD)");
        assert_eq!(others_with_access(&with_sacl, ME), NONE);
    }
}
