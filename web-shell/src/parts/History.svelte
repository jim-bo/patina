<script>
  import { viewer } from "../lib/viewer.svelte.js";
  import { act } from "../lib/shell.svelte.js";
  import Icon from "./Icon.svelte";
  const s = $derived(viewer.page?.slide);
</script>
<div class="tools" role="group" aria-label="History">
  <button aria-label="Undo" title={s?.undo ? `Undo ${s.undo}` : "Nothing to undo"} disabled={!s?.undo} onclick={() => act("edit.undo")}><Icon name="undo" /></button>
  <button aria-label="Redo" title={s?.redo ? `Redo ${s.redo}` : "Nothing to redo"} disabled={!s?.redo} onclick={() => act("edit.redo")}><Icon name="redo" /></button>
</div>
