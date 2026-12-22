<script>
  import Icon from "./Icon.svelte";
  let { on, label, flip } = $props();
</script>
<button class="icon" aria-pressed={on} aria-label="{on ? 'Hide' : 'Show'} {label}" title="{on ? 'Hide' : 'Show'} {label}" onclick={flip}><Icon name={on ? "eye" : "off"} /></button>
