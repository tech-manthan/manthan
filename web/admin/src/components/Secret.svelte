<!-- Shows a value that is displayed only once (new API key, invite link), with a copy button. -->
<script lang="ts">
  import CopyButton from './CopyButton.svelte';
  let { label, value, hint }: { label: string; value: string; hint: string } = $props();
  const id = `secret-${Math.random().toString(36).slice(2)}`;
</script>

<div class="secret">
  <label for={id}>{label}</label>
  <input {id} type="text" readonly {value} class="mono" onfocus={(e) => e.currentTarget.select()} />
  <CopyButton {value} />
  <p class="muted">{hint}</p>
</div>
