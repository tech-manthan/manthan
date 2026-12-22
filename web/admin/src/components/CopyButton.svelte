<!-- Copies a value to the clipboard (the Clipboard API; no execCommand fallback). -->
<script lang="ts">
  let { value, label = 'Copy' }: { value: string; label?: string } = $props();
  let done = $state<string | null>(null);

  async function copy(): Promise<void> {
    try {
      await navigator.clipboard.writeText(value);
      done = 'Copied';
    } catch {
      done = 'Copy failed: select the text and copy it yourself';
    }
  }
</script>

<button type="button" class="secondary" onclick={copy}>{label}</button>
<span class="muted" role="status">{done ?? ''}</span>
