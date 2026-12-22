<script>
  import { m, undo, redo } from "../lib/state.svelte.js";
  import Icon from "./Icon.svelte";
</script>
<div class="tools" role="group" aria-label="History">
  <button aria-label="Undo" title={m.undo.length ? `Undo ${m.undo.at(-1).what}` : "Nothing to undo"} disabled={!m.undo.length} onclick={undo}><Icon name="undo" /></button>
  <button aria-label="Redo" title={m.redo.length ? `Redo ${m.redo.at(-1).what}` : "Nothing to redo"} disabled={!m.redo.length} onclick={redo}><Icon name="redo" /></button>
</div>
