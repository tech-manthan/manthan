<!-- Renders any JSON value as text in a <code> element (never as markup). -->
<script lang="ts">
  import { json } from '../lib/format';
  let { value }: { value: unknown } = $props();
</script>

<code class="json">{json(value)}</code>
