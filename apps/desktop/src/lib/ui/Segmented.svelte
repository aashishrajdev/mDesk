<script lang="ts">
  // The mono ON / OFF switch from the design (replaces toggle-row cards).
  let { on = $bindable(false), label }: { on?: boolean; label: string } = $props();
</script>

<div role="group" aria-label={label}>
  <button class="mono" aria-pressed={on} onclick={() => (on = true)}>ON</button>
  <button class="mono" aria-pressed={!on} onclick={() => (on = false)}>OFF</button>
</div>

<style>
  div {
    display: inline-flex;
    border: 1px solid var(--line);
    border-radius: 8px;
    overflow: hidden;
  }
  button {
    border: 0;
    background: transparent;
    color: var(--muted);
    font-size: 11px;
    padding: 0 10px;
    min-height: 32px;
    min-width: var(--target);
    cursor: pointer;
  }
  button[aria-pressed="true"] {
    background: var(--text);
    color: var(--bg);
  }
</style>
