<!-- The CAPTCHA widget. Renders into a container once the provider script has loaded and
     reports the token (or null when it expires or fails) through `ontoken`. Re-mount it
     (e.g. inside {#key}) to get a fresh challenge. -->
<script lang="ts">
  import { onMount } from 'svelte';
  import { loadCaptcha, type CaptchaInfo } from '../lib/captcha';

  let { info, ontoken }: { info: CaptchaInfo; ontoken: (token: string | null) => void } = $props();

  let box: HTMLDivElement | undefined = $state();
  let status = $state<'loading' | 'ready' | 'error'>('loading');
  let message = $state('');

  onMount(() => {
    let id: string | undefined;
    let gone = false;
    ontoken(null);
    loadCaptcha(info.scriptUrl).then(
      (api) => {
        if (gone || !box) return;
        id = api.render(box, {
          sitekey: info.siteKey,
          callback: (t) => ontoken(t),
          'expired-callback': () => ontoken(null),
          'error-callback': () => {
            ontoken(null);
            message = 'The CAPTCHA check failed. Reload the page to try again.';
          },
        });
        status = 'ready';
      },
      (e: unknown) => {
        status = 'error';
        message = e instanceof Error ? e.message : 'The CAPTCHA could not be loaded.';
      },
    );
    return () => {
      gone = true;
      if (id !== undefined) window.turnstile?.remove(id);
    };
  });
</script>

<div class="captcha">
  <p class="muted" id="captcha-label">Please confirm you are a person.</p>
  <div bind:this={box} data-testid="captcha-box" aria-describedby="captcha-label"></div>
  {#if status === 'loading'}<p class="muted" role="status">Loading the check…</p>{/if}
  {#if message}<p class="notice error" role="alert">{message}</p>{/if}
</div>
