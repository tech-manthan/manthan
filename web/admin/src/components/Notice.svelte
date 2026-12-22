<!-- A status or error message, announced to screen readers. Text only. -->
<script lang="ts">
  let { kind = 'info', text }: { kind?: 'info' | 'error' | 'success'; text: string | null | undefined } = $props();
</script>

{#if text}
  <p class="notice {kind}" role={kind === 'error' ? 'alert' : 'status'}>{text}</p>
{/if}
