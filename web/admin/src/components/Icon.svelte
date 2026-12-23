<!-- Small line icons (own drawings, 20×20 grid, stroke = currentColor). Decorative: always
     next to a text label, so they are hidden from assistive tech. -->
<script lang="ts" module>
  export type IconName =
    | 'dashboard' | 'models' | 'users' | 'invites' | 'waitlist' | 'plans' | 'flags' | 'usage' | 'audit'
    | 'catalog' | 'account' | 'menu' | 'close' | 'chevron' | 'signout' | 'device';
</script>

<script lang="ts">
  let { name }: { name: IconName } = $props();
</script>

<svg class="icon" viewBox="0 0 20 20" width="20" height="20" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false">
  {#if name === 'dashboard'}
    <path d="M3.5 13.5a6.5 6.5 0 1 1 13 0" /><path d="M10 13.5l3.2-4" /><path d="M3 16.5h14" />
  {:else if name === 'models'}
    <rect x="3.5" y="3.5" width="13" height="4" rx="1" /><rect x="3.5" y="12.5" width="13" height="4" rx="1" /><path d="M6.5 5.5h.01M6.5 14.5h.01M10 7.5v5" />
  {:else if name === 'catalog'}
    <path d="M10 3v9" /><path d="M6.5 8.5L10 12l3.5-3.5" /><path d="M3.5 13v2.5a1 1 0 0 0 1 1h11a1 1 0 0 0 1-1V13" />
  {:else if name === 'users'}
    <circle cx="7.5" cy="7" r="2.75" /><path d="M2.5 16c.6-2.6 2.6-4 5-4s4.4 1.4 5 4" /><path d="M13 4.6a2.6 2.6 0 0 1 0 4.8M14.5 12.4c1.5.5 2.6 1.7 3 3.6" />
  {:else if name === 'invites'}
    <rect x="2.5" y="4.5" width="15" height="11" rx="1.5" /><path d="M3 5.5l7 5.5 7-5.5" />
  {:else if name === 'waitlist'}
    <circle cx="10" cy="10" r="7" /><path d="M10 6v4l2.5 1.5" />
  {:else if name === 'plans'}
    <path d="M10 3l7 3.5-7 3.5-7-3.5z" /><path d="M3 10l7 3.5 7-3.5" /><path d="M3 13.5L10 17l7-3.5" />
  {:else if name === 'flags'}
    <path d="M4.5 17.5v-14" /><path d="M4.5 4h10l-2 3.5 2 3.5h-10" />
  {:else if name === 'usage'}
    <path d="M3 16.5h14" /><path d="M5.5 13.5v-3M9 13.5V6M12.5 13.5V9M16 13.5V4" />
  {:else if name === 'audit'}
    <rect x="4" y="2.5" width="12" height="15" rx="1.5" /><path d="M7 6.5h6M7 10h6M7 13.5h3.5" />
  {:else if name === 'account'}
    <circle cx="10" cy="7.5" r="3" /><path d="M4 17c.8-3 3.2-4.5 6-4.5s5.2 1.5 6 4.5" />
  {:else if name === 'device'}
    <rect x="2.5" y="4" width="15" height="9.5" rx="1.25" /><path d="M7 16.5h6M10 13.5v3" />
  {:else if name === 'menu'}
    <path d="M3 5.5h14M3 10h14M3 14.5h14" />
  {:else if name === 'close'}
    <path d="M5 5l10 10M15 5L5 15" />
  {:else if name === 'chevron'}
    <path d="M6 8l4 4 4-4" />
  {:else if name === 'signout'}
    <path d="M8 3.5H4.5v13H8" /><path d="M12 6.5L15.5 10 12 13.5M15.5 10H8" />
  {/if}
</svg>
