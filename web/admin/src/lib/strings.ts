// Fixed texts that the specs prescribe word for word.

/** api.md § `POST /auth/device/approve` (GAP-07). */
export const DEVICE_WARNING =
  'Only continue if you started this login yourself, on a device in front of you. Nobody from Manthan will ever send you a code.';

/** Shown on 400 `captcha_failed`. */
export const CAPTCHA_FAILED = 'The CAPTCHA check was missing or not accepted. Complete the check below and try again.';

/** Shown when the server asks for a CAPTCHA but reports none to load. */
export const CAPTCHA_UNAVAILABLE =
  'The server asks for a CAPTCHA, but none is configured for this page. Ask the administrator.';
