//! The web UI's white-label theme (`ui.theme.*`): the checks a theme value must pass before it is
//! stored, and the [`Theme`] that `GET /auth/config` publishes. The checks are the same as the web
//! UI's own (`parseTheme`), so a stored value is never one the UI would throw away, and a theme can
//! never carry CSS or make a page load something from another origin.

use manthan_protocol::manthan::auth::{Theme, ThemeLogo, ThemePalette};
use manthan_protocol::manthan::{ThemeFont, ThemeMode};

use crate::accessors::{parsed, text};
use crate::{EvalContext, Flags};

/// Prefix of every theme flag.
pub(crate) const PREFIX: &str = "ui.theme.";

/// Longest product name, in characters.
const MAX_PRODUCT_NAME: usize = 60;
/// Longest sign-in headline, in characters.
const MAX_HEADLINE: usize = 120;
/// Longest logo value, in characters: a data URL of about 44 kB of image, so that the override
/// fits the 64 KiB body limit of the admin API.
pub const MAX_LOGO_CHARS: usize = 60_000;

/// Checks a value for the string flag `key` under `ui.theme.`. The empty string always passes: it
/// means "keep the built-in value".
pub(crate) fn check(key: &str, value: &str) -> Result<(), String> {
    if value.is_empty() {
        return Ok(());
    }
    let field = key.strip_prefix(PREFIX).unwrap_or(key);
    match field {
        "product_name" => check_label(value, MAX_PRODUCT_NAME),
        "sign_in_headline" => check_label(value, MAX_HEADLINE),
        "logo.light" | "logo.dark" => {
            if value.chars().count() > MAX_LOGO_CHARS {
                Err(format!("must be at most {MAX_LOGO_CHARS} characters"))
            } else if is_safe_asset(value) {
                Ok(())
            } else {
                Err(
                    "must be a same-origin path such as /brand/logo.svg, or a base64 \
                     data:image/png, data:image/svg+xml or data:image/webp URL"
                        .into(),
                )
            }
        }
        _ if is_hex(value) => Ok(()),
        _ => Err("must be a colour such as #FF5B1F or #F50".into()),
    }
}

/// Plain text for a label: at most `max` characters, no control or bidi-override characters.
fn check_label(value: &str, max: usize) -> Result<(), String> {
    if value.chars().count() > max {
        return Err(format!("must be at most {max} characters"));
    }
    if value.chars().any(|c| c.is_control() || is_bidi_control(c)) {
        return Err("must be one line without control characters".into());
    }
    if value.trim().is_empty() {
        return Err("must not be only spaces; leave it empty for the built-in text".into());
    }
    Ok(())
}

/// Marks that change the direction of the text around them (LRM, RLM, embeddings, isolates).
fn is_bidi_control(c: char) -> bool {
    matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// `#rgb` or `#rrggbb`, nothing else (no colour names, no CSS).
pub fn is_hex(value: &str) -> bool {
    value
        .strip_prefix('#')
        .is_some_and(|h| matches!(h.len(), 3 | 6) && h.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// A logo the page may load: an absolute same-origin path of URL-safe characters without `.` or
/// `..` segments, or a base64 PNG, SVG or WebP data URL.
pub fn is_safe_asset(value: &str) -> bool {
    for kind in ["png", "svg+xml", "webp"] {
        if let Some(data) = value.strip_prefix(&format!("data:image/{kind};base64,")) {
            let body = data.trim_end_matches('=');
            return !body.is_empty()
                && data.len() - body.len() <= 2
                && body
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
        }
    }
    let Some(path) = value.strip_prefix('/') else {
        return false;
    };
    !path.starts_with('/')
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._~-/".contains(&b))
        && !path
            .split('/')
            .any(|segment| segment == "." || segment == "..")
}

/// The theme to publish: every theme flag that differs from its default, or `None` when none does.
pub(crate) fn theme<F: Flags + ?Sized>(flags: &F, ctx: &EvalContext) -> Option<Theme> {
    let get = |field: &str| {
        let value = text(flags, &format!("{PREFIX}{field}"), ctx);
        let value = value.trim();
        (!value.is_empty() && check(field, value).is_ok()).then(|| value.to_owned())
    };
    let mode: ThemeMode = parsed(flags, "ui.theme.mode", ctx);
    let font: ThemeFont = parsed(flags, "ui.theme.font", ctx);
    let logo = ThemeLogo {
        light: get("logo.light"),
        dark: get("logo.dark"),
    };
    let palette = |scheme: &str| {
        let mut p = ThemePalette::default();
        for name in ThemePalette::FIELDS {
            if let Some(slot) = p.field_mut(name) {
                *slot = get(&format!("{scheme}.{name}"));
            }
        }
        (p != ThemePalette::default()).then_some(p)
    };
    let theme = Theme {
        product_name: get("product_name"),
        accent: get("accent"),
        mode: (mode != ThemeMode::System).then_some(mode),
        font: (font != ThemeFont::Plex).then_some(font),
        sign_in_headline: get("sign_in_headline"),
        logo: (logo != ThemeLogo::default()).then_some(logo),
        light: palette("light"),
        dark: palette("dark"),
    };
    (theme != Theme::default()).then_some(theme)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_are_hex_only() {
        for ok in ["#fff", "#FF5B1F", "#a1B2c3"] {
            assert!(check("ui.theme.accent", ok).is_ok(), "{ok}");
        }
        for bad in [
            "fff",
            "#ffff",
            "#ggg",
            "red",
            "#fff;background:url(x)",
            "rgb(0,0,0)",
            " #fff",
        ] {
            assert!(check("ui.theme.light.bg", bad).is_err(), "{bad}");
        }
        assert!(check("ui.theme.dark.plate_fg", "").is_ok());
    }

    #[test]
    fn logos_stay_on_this_origin() {
        for ok in [
            "/brand/logo.svg",
            "/a/b-c_d~e.png",
            "data:image/png;base64,iVBORw0KGgo=",
            "data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=",
            "data:image/webp;base64,UklGRg",
        ] {
            assert!(is_safe_asset(ok), "{ok}");
        }
        for bad in [
            "https://example.com/logo.png",
            "//example.com/logo.png",
            "logo.png",
            "/brand/../secret",
            "/brand/./x",
            "/a b.png",
            "/a?x=1",
            "javascript:alert(1)",
            "data:image/gif;base64,R0lGOD",
            "data:text/html;base64,PGgxPg==",
            "data:image/svg+xml,<svg onload=alert(1)>",
            "data:image/png;base64,",
            "data:image/png;base64,abc===",
            "data:image/png;base64,ab cd",
        ] {
            assert!(!is_safe_asset(bad), "{bad}");
        }
        let huge = format!("data:image/png;base64,{}", "A".repeat(MAX_LOGO_CHARS));
        assert!(check("ui.theme.logo.light", &huge).is_err());
    }

    #[test]
    fn labels_are_one_short_line() {
        assert!(check("ui.theme.product_name", "Acme AI").is_ok());
        assert!(check("ui.theme.product_name", &"x".repeat(61)).is_err());
        assert!(check("ui.theme.sign_in_headline", &"x".repeat(120)).is_ok());
        assert!(check("ui.theme.sign_in_headline", &"x".repeat(121)).is_err());
        for bad in ["a\nb", "a\u{7}b", "evil\u{202e}gnp.exe", "\u{2066}x", "   "] {
            assert!(check("ui.theme.product_name", bad).is_err(), "{bad:?}");
        }
    }
}
