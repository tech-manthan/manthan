<!-- "Load more" for cursor pagination (`has_more` / `last_id`). -->
<script lang="ts">
  let { more, busy = false, onmore }: { more: boolean; busy?: boolean; onmore: () => void } = $props();
</script>

{#if more}
  <p><button type="button" class="secondary" disabled={busy} onclick={onmore}>{busy ? 'Loading…' : 'Load more'}</button></p>
{/if}
