//! The HTML part: table layout with inline styles, which every mail client renders the same way.
//! Ink on a light ground; the accent is only the thin rule at the top. The wordmark is text: no
//! remote images, no tracking pixels, no external fonts. Every interpolated value is escaped.

use std::fmt::Write as _;

use super::{Block, Brand, Letter};

const GROUND: &str = "#F1F1EF";
const SURFACE: &str = "#FFFFFF";
const INK: &str = "#17181A";
const MUTED: &str = "#5F6166";
const LINE: &str = "#D9D9D5";
const SANS: &str = "-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif";
const MONO: &str = "ui-monospace,SFMono-Regular,Menlo,Consolas,monospace";

/// Text for an element or an attribute value.
pub(super) fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Only web links become `href`s; anything else is shown as text.
fn is_web_link(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

/// `#rrggbb`, or the default accent (config validation already refuses anything else).
fn accent(brand: &Brand) -> String {
    let ok = brand.accent.len() == 7
        && brand.accent.starts_with('#')
        && brand.accent[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if ok {
        brand.accent.clone()
    } else {
        Brand::default().accent
    }
}

fn paragraph(out: &mut String, text: &str) {
    let lines: Vec<String> = text.lines().map(escape).collect();
    let _ = writeln!(
        out,
        "<tr><td style=\"padding:16px 32px 0 32px;\"><p style=\"margin:0;font-family:{SANS};\
         font-size:15px;line-height:1.6;color:{INK};\">{}</p></td></tr>",
        lines.join("<br>")
    );
}

fn link(out: &mut String, label: &str, url: &str) {
    if !is_web_link(url) {
        paragraph(out, url);
        return;
    }
    let (label, url) = (escape(label), escape(url));
    let _ = writeln!(
        out,
        "<tr><td style=\"padding:20px 32px 0 32px;\">\
         <table role=\"presentation\" cellpadding=\"0\" cellspacing=\"0\" border=\"0\"><tr>\
         <td style=\"background-color:{INK};border-radius:4px;\">\
         <a href=\"{url}\" style=\"display:inline-block;padding:12px 22px;font-family:{SANS};\
         font-size:15px;font-weight:600;line-height:1.2;color:{SURFACE};text-decoration:none;\">\
         {label}</a></td></tr></table>\
         <p style=\"margin:12px 0 0 0;font-family:{SANS};font-size:13px;line-height:1.5;\
         color:{MUTED};\">Or copy this link into your browser:<br>\
         <a href=\"{url}\" style=\"color:{INK};word-break:break-all;\">{url}</a></p>\
         </td></tr>"
    );
}

fn facts(out: &mut String, facts: &[(&str, String)]) {
    let _ = writeln!(
        out,
        "<tr><td style=\"padding:16px 32px 0 32px;\">\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" \
         border=\"0\" style=\"border-top:1px solid {LINE};\">"
    );
    for (label, value) in facts {
        let _ = writeln!(
            out,
            "<tr><td style=\"padding:8px 16px 8px 0;border-bottom:1px solid {LINE};\
             font-family:{SANS};font-size:13px;color:{MUTED};white-space:nowrap;\
             vertical-align:top;\">{}</td><td style=\"padding:8px 0;border-bottom:1px solid \
             {LINE};font-family:{MONO};font-size:13px;color:{INK};word-break:break-all;\">{}\
             </td></tr>",
            escape(label),
            escape(value)
        );
    }
    out.push_str("</table></td></tr>\n");
}

/// The whole HTML document of `letter`.
pub(super) fn render(brand: &Brand, letter: &Letter) -> String {
    let name = escape(&brand.product_name);
    let subject = escape(&letter.subject);
    let heading = escape(&letter.heading);
    let accent = accent(brand);
    let mut out = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <meta name=\"color-scheme\" content=\"light\">\n\
         <meta name=\"supported-color-schemes\" content=\"light\">\n\
         <title>{subject}</title>\n</head>\n\
         <body style=\"margin:0;padding:0;background-color:{GROUND};\">\n\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" \
         border=\"0\" style=\"background-color:{GROUND};\">\n\
         <tr><td align=\"center\" style=\"padding:32px 16px;\">\n\
         <table role=\"presentation\" width=\"100%\" cellpadding=\"0\" cellspacing=\"0\" \
         border=\"0\" style=\"max-width:560px;background-color:{SURFACE};border:1px solid {LINE};\">\n\
         <tr><td style=\"height:3px;line-height:3px;font-size:0;background-color:{accent};\">\
         &nbsp;</td></tr>\n\
         <tr><td style=\"padding:28px 32px 0 32px;font-family:{SANS};font-size:15px;\
         font-weight:700;letter-spacing:0.02em;color:{INK};\">{name}</td></tr>\n\
         <tr><td style=\"padding:20px 32px 0 32px;\"><h1 style=\"margin:0;font-family:{SANS};\
         font-size:22px;line-height:1.3;font-weight:600;color:{INK};\">{heading}</h1></td></tr>\n"
    );
    for block in &letter.blocks {
        match block {
            Block::Text(text) => paragraph(&mut out, text),
            Block::Link { label, url } => link(&mut out, label, url),
            Block::Facts(list) => facts(&mut out, list),
        }
    }
    let _ = write!(
        out,
        "<tr><td style=\"padding:28px 32px 28px 32px;\"><p style=\"margin:0;padding-top:16px;\
         border-top:1px solid {LINE};font-family:{SANS};font-size:12px;line-height:1.5;\
         color:{MUTED};\">This is an automated message from {name}.</p></td></tr>\n\
         </table>\n</td></tr>\n</table>\n</body>\n</html>\n"
    );
    out
}
