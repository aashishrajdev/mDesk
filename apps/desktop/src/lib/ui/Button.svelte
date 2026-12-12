<script lang="ts">
  import type { Snippet } from "svelte";
  import type { HTMLButtonAttributes } from "svelte/elements";

  let {
    variant = "outline",
    children,
    ...rest
  }: { variant?: "primary" | "outline" | "quiet" | "danger"; children: Snippet } & HTMLButtonAttributes = $props();
</script>

<button class={variant} {...rest}>{@render children()}</button>

<style>
  button {
    min-height: var(--target);
    padding: 0 var(--space-4);
    border-radius: var(--radius);
    border: 1px solid var(--line);
    background: transparent;
    font-size: 14px;
    font-weight: 500;
    cursor: pointer;
    transition: background var(--dur) var(--ease);
  }
  .primary {
    background: var(--accent);
    color: var(--on-accent);
    border-color: var(--accent);
    font-weight: 600;
  }
  .outline:hover {
    background: var(--raise);
  }
  .quiet {
    border-color: transparent;
    background: var(--raise);
    padding: 0 var(--space-3);
  }
  .quiet:hover {
    border-color: var(--line);
  }
  .danger {
    border-color: var(--danger);
    color: var(--danger);
    font-weight: 600;
  }
  .danger:hover {
    background: color-mix(in srgb, var(--danger) 14%, transparent);
  }
  button:disabled {
    opacity: 0.5;
    cursor: default;
  }
</style>
