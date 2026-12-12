<script lang="ts">
  // A phone's notifications, to answer or clear from here.
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import Button from "$lib/ui/Button.svelte";
  import type { NetEvent, Notice } from "$lib/net";

  type Props = { fingerprint: string; name: string; answering: { key: string; text: string } };
  let { fingerprint, name, answering = $bindable() }: Props = $props();
  let notices = $state<Notice[]>([]);
  let error = $state("");

  async function refresh() {
    notices = await invoke<Notice[]>("notices", { fingerprint });
  }
  $effect(() => {
    refresh();
    const off = listen<NetEvent>("net", ({ payload: e }) => void (e.fingerprint === fingerprint && refresh()));
    return () => void off.then((stop) => stop());
  });

  async function answer(key: string, text: string | null) {
    error = "";
    try {
      await invoke("answer_notice", { fingerprint, key, text });
      answering = { key: "", text: "" };
      await refresh();
    } catch (e) {
      error = String(e);
    }
  }

  const icon = (bytes: number[]) => `data:image/png;base64,${btoa(String.fromCharCode(...bytes))}`;
  const time = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const focus = (field: HTMLInputElement) => (field.focus(), field.scrollIntoView({ block: "center" }));
</script>

<section aria-label="Notifications of {name}">
  <h3 class="label">Notifications</h3>
  {#if !notices.length}
    <p class="muted">None right now. New ones on {name} show up here.</p>
  {/if}
  <ul>
    {#each notices as n (n.key)}
      <li>
        <div class="top">
          {#if n.icon.length}<img src={icon(n.icon)} width="18" height="18" alt="" />{/if}
          <span class="label app">{n.app}</span>
          <span class="label">{time(n.time)}</span>
        </div>
        {#if n.title}<p class="title">{n.title}</p>{/if}
        {#if n.text}<p class="text">{n.text}</p>{/if}
        {#if answering.key === n.key}
          <form onsubmit={(e) => (e.preventDefault(), answering.text.trim() && answer(n.key, answering.text))}>
            <input aria-label="Answer {n.title || n.app}" autocomplete="off" bind:value={answering.text} {@attach focus} />
            <Button variant="primary" type="submit" disabled={!answering.text.trim()}>Send</Button>
          </form>
        {:else}
          <div class="acts">
            {#if n.reply}<Button onclick={() => (answering = { key: n.key, text: "" })}>Reply</Button>{/if}
            <Button variant="quiet" aria-label="Clear {n.title || n.app}" onclick={() => answer(n.key, null)}>Clear</Button>
          </div>
        {/if}
      </li>
    {/each}
  </ul>
  {#if error}<p class="error" role="alert">{error}</p>{/if}
</section>

<style>
  h3,
  p,
  ul {
    margin: 0;
    padding: 0;
  }
  section,
  ul {
    display: grid;
    gap: var(--space-3);
  }
  .muted {
    color: var(--muted);
  }
  li {
    list-style: none;
    display: grid;
    gap: var(--space-1);
    padding: var(--space-3);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg);
  }
  .top {
    display: flex;
    align-items: center;
    gap: var(--space-2);
  }
  .app {
    flex: 1;
    overflow: hidden;
    text-overflow: ellipsis;
    white-space: nowrap;
  }
  .title {
    font-weight: 600;
  }
  .title,
  .text {
    overflow-wrap: anywhere;
  }
  .text {
    white-space: pre-line;
  }
  .acts {
    display: flex;
    gap: var(--space-2);
  }
  form {
    display: flex;
    gap: var(--space-2);
    margin-top: var(--space-2);
  }
  input {
    flex: 1;
    min-width: 0;
    min-height: var(--target);
    box-sizing: border-box;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--panel);
    padding: 0 var(--space-3);
  }
  .error {
    background: var(--raise);
    border-radius: var(--radius-s);
    padding: var(--space-2) var(--space-3);
  }
</style>
