Every page has a **Theme** button in its header: the front page, the sign-in and sign-up pages,
the other signed-out pages, the console and the [web chat](../web-chat/) (next to the person's
name). It offers **System** (follow the device's light or dark setting), **Light** and **Dark**,
and the page changes at once, without a reload. The documentation's own theme select follows the
same choice.

- It is one choice for every page of the server, and wins over the **Light or dark** setting
  above. Someone who never picks one sees your setting.
- Your name, logo, accent colour, font and colours stay in both modes; only light or dark changes.
- Signed in, the choice is saved with the person's account, so it follows them to other browsers
  and devices: after signing in, the saved choice applies. An account without a saved choice
  takes the one made in that browser.
- Signed out, it is kept in a small cookie, `manthan_theme`, that holds nothing else and nothing
  secret. The server reads it so the page opens in the right colours, with no flash of the other
  mode. (The web chat's older cookie of its own, `manthan_chat_theme`, is moved into this one the
  first time the chat opens, and then deleted.)
---
title: Appearance and branding
description: Put your own name, logo and colours on the web console, the sign-in pages and the front page, from Settings → Appearance or with flags.
sidebar:
  order: 14
---

Every page Manthan Server shows in a browser (the sign-in and sign-up pages, the web console and
the public [front page](../front-page/)) uses one **theme**. Out of the box it is Manthan's own
look. You can replace the name, the logo and every colour, so the server looks like your
organisation's own.

## Settings → Appearance

Admins open **Settings → Appearance** in the web console. The page has:

| Field | What it changes |
|---|---|
| **Product name** | The name in the header, the browser tab title and on the sign-in page. At most 60 characters |
| **Logo** | Your logo, also used as the tab icon. Upload an SVG, PNG or WebP file of under about 44 kB (an SVG is usually much smaller). Without one, the Manthan mark is shown |
| **Logo on dark backgrounds** | A second version for dark mode, only if your logo does not stand out on dark backgrounds. Without one, the first logo is used in both modes |
| **Accent colour** | Lamps, charts and progress bars. Buttons with text on them use a darker shade of it, worked out so the text stays readable; the page shows that shade and its contrast |
| **Light or dark** | Always light, always dark, or **Match each device** (each person's own setting; the default). This is the starting point: each person can still pick their own with the **Theme** button (see below) |
| **Font** | IBM Plex Sans and Plex Mono (the default, served by your server), or the device's own fonts |
| **Sign-in page headline** | The line on the sign-in page. At most 120 characters |
| **Every colour, for light and dark** | The 13 colours of each scheme: page background, cards, text, borders, the readout panel, success and error text, highlights |

A **live preview** shows the result in light and in dark mode as you type. Nothing changes for
anyone until you press **Save changes**. Then everyone sees the new look the next time a page
loads.

- **Use the default** next to a field puts Manthan's value back for that field alone.
- **Reset everything to Manthan's look** does that for all fields at once (still only after you
  save).
- **Discard changes** throws away what you have not saved.
- **Try it in this tab** shows your draft across the whole console, in this browser tab only,
  until you press **Stop trying it** or reload.

Colours are colour codes such as `#FF5B1F` or `#F50`; the page refuses anything else before
saving. Keep text readable: aim for a contrast of at least 4.5:1 between text and its
background.

### Each person's own light or dark choice

Every page has a **Theme** button in its header: the front page, the sign-in and sign-up pages,
the other signed-out pages and the console. It offers **System** (follow the device's light or
dark setting), **Light** and **Dark**, and the page changes at once, without a reload.

- The choice is for that browser, and wins over the **Light or dark** setting above. Someone who
  never picks one sees your setting.
- Your name, logo, accent colour, font and colours stay in both modes; only light or dark changes.
- It is kept in a small cookie, `manthan_theme`, that holds nothing else and nothing secret. The
  server reads it so the page opens in the right colours, with no flash of the other mode.
- The [web chat](../web-chat/) uses the same choice. Picking in the chat's settings changes it
  for the console and front page too, and picking in the console while signed in changes the
  choice saved with the person's chat settings.
- **Try it in this tab** shows your draft exactly as you set it, whatever you picked yourself.

### Front page

Below the theme, the **Front page** section holds the front page's own settings: the one-line
**Description** under the name, whether the page **lists the models**, and the **Runs on Manthan**
line in the footer. Each one is saved on its own, at once. **Open the front page** shows the page
in a new tab (it is at `/ui/welcome` while you are signed in; your `ui.base_path` followed by
`/welcome`). See [Server front page](../front-page/) for what the page shows and makes public.

## The flags behind it

Each field is a runtime flag under `ui.theme.`, so a theme can also live in the config file or
be set with the CLI, like any other [feature flag](../feature-flags/). An empty value (and
`system` / `plex` for the mode and font) means "Manthan's default".

| Flag | Value |
|---|---|
| `ui.theme.product_name` | text, one line, at most 60 characters |
| `ui.theme.logo.light`, `ui.theme.logo.dark` | an absolute path on your server, such as `/brand/logo.svg`, or a `data:image/png;base64,…`, `data:image/svg+xml;base64,…` or `data:image/webp;base64,…` URL, at most 60 000 characters |
| `ui.theme.accent` | colour code |
| `ui.theme.mode` | `light`, `dark` or `system` |
| `ui.theme.font` | `plex` or `system` |
| `ui.theme.sign_in_headline` | text, one line, at most 120 characters |
| `ui.theme.light.<colour>`, `ui.theme.dark.<colour>` | colour code; `<colour>` is one of `bg`, `surface`, `fg`, `muted`, `line`, `field`, `plate`, `plate_fg`, `plate_muted`, `plate_line`, `ok`, `err`, `hl` |

For example, in `manthan.toml`:

```toml
[flags.ui.theme]
product_name = "Acme AI"
accent = "#0A7F5A"
sign_in_headline = "Acme's private models, on our own hardware."
```

or with the CLI:

```sh
manthan-server --config <config> flags set ui.theme.accent '"#0A7F5A"'
```

A value set in **Settings → Appearance** is an override and wins over the config file. **Use the
default** removes the override, so the config file's value applies again if it sets one.

## Safe by design

The theme is public: the sign-in page needs it before anyone signs in, so `GET /auth/config`
returns it to everyone. It holds only names, colours and images, and the server checks every
value when it is set, with the same rules the pages use when they read it:

- colours must be colour codes, so a theme can never carry other CSS;
- a logo must come from your own server or be embedded in the theme itself; the pages never load
  an image from another site, and the console's content security policy would refuse it anyway;
- names and headlines are plain text on one line, shown as text, never as HTML.

A value that breaks these rules is refused with `invalid_flag_value`, and the pages keep
Manthan's default for anything they do not accept.
