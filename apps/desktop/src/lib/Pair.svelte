<script lang="ts">
  // Pairing: show our code for the other device to type, or type the code the other device shows.
  import { invoke } from "@tauri-apps/api/core";
  import { onMount } from "svelte";
  import Button from "$lib/ui/Button.svelte";
  import { updateNote, type Me, type Nearby } from "$lib/net";

  // `to`: fingerprint of the nearby device to pair with, or "" for one typed in by address.
  let { me, devices, to = $bindable() }: { me: Me; devices: Nearby[]; to: string } = $props();

  const LIFETIME = 60; // seconds a code is shown, as the design promises
  let code = $state("");
  // The page for phones: its address and a QR code with the code in it, or why there is none.
  let web = $state<{ url: string; qr: string } | { error: string }>();
  let left = $state(LIFETIME);
  let deadline = 0;
  let addr = $state("");
  let typed = $state("");
  let error = $state("");
  let busy = $state(false);

  const target = $derived(devices.find((d) => d.fingerprint === to));
  const outdated = $derived(target && target.version !== me.version ? updateNote(target.name, target.version, me.version) : "");
  const there = $derived(target?.name ?? "the other device");

  async function show() {
    ({ code, web } = await invoke<{ code: string; web: typeof web }>("open_pairing"));
    deadline = Date.now() + LIFETIME * 1000;
    left = LIFETIME;
  }

  onMount(() => {
    show();
    const tick = setInterval(() => {
      left = Math.max(0, Math.ceil((deadline - Date.now()) / 1000));
      if (left === 0 && code) {
        code = "";
        invoke("close_pairing");
      }
    }, 500);
    return () => {
      clearInterval(tick);
      invoke("close_pairing");
    };
  });

  // Success needs nothing here: both sides get a "paired" event, and the desk closes this panel.
  async function pair(e: SubmitEvent) {
    e.preventDefault();
    busy = true;
    error = "";
    try {
      await invoke("pair", { addr: target?.addr ?? addr, code: typed });
    } catch (err) {
      error = String(err);
    }
    busy = false;
  }
</script>

<div>
  <div class="label">Pair</div>
  <h2 id="panel-title">Pair with {target?.name ?? "a device"}</h2>
  <p class="muted">
    Type this code on {there}, under Pair a device. It works once and expires in a minute.
  </p>
</div>

{#if code}
  <p class="code mono">
    {#each [...code] as digit, i}<span class:gap={i === 3}>{digit}</span>{/each}
  </p>
  <div class="wait">
    <div class="bar" aria-hidden="true"><div style:width="{(left / LIFETIME) * 100}%"></div></div>
    <span class="label">Waiting · {left} s</span>
  </div>
  {#if web && "url" in web}
    <div class="phone">
      <img src="data:image/svg+xml,{encodeURIComponent(web.qr)}" width="148" height="148" alt="QR code of the page for phones" />
      <div>
        <h3>iPhone, iPad or Android</h3>
        <p class="muted">
          Scan this with the camera. The browser warns once, because this computer made its own certificate: choose
          Show Details or Advanced, then go on to the page.
        </p>
      </div>
      <p class="label">Or open {web.url}</p>
    </div>
  {:else if web}
    <p class="error">{web.error}</p>
  {/if}
{:else if left === 0}
  <div class="wait">
    <span class="label">Code expired</span>
    <Button onclick={show}>Show a new code</Button>
  </div>
{/if}

<form onsubmit={pair}>
  <h3>Or type the code shown on {there}</h3>
  <label for="pair-to">Device</label>
  <select id="pair-to" bind:value={to}>
    {#each devices as d (d.fingerprint)}<option value={d.fingerprint}>{d.name}</option>{/each}
    <option value="">Not on the list: connect by address</option>
  </select>
  {#if !target}
    <label for="pair-addr">Address</label>
    <input id="pair-addr" class="mono" placeholder="192.168.1.20" autocomplete="off" required bind:value={addr} />
  {/if}
  <label for="pair-code">Code from {there}</label>
  <input id="pair-code" class="mono" inputmode="numeric" autocomplete="one-time-code" maxlength="7" required bind:value={typed} />
  <Button variant="primary" type="submit" disabled={busy || !!outdated}>{busy ? "Pairing…" : "Pair"}</Button>
  <p class="error" role="alert">{outdated || error}</p>
</form>

<p class="label foot">
  This device: {me.addr ?? "address unknown"} · SHA-256 {me.fingerprint.slice(0, 12).match(/../g)?.join(":")} … {me.fingerprint.slice(-2)}<br />
  Encrypted end to end · no account · no cloud
</p>

<style>
  h2 {
    margin: 6px 0;
    font-size: 24px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  h3 {
    margin: 0;
    font-size: 14px;
    font-weight: 500;
  }
  .muted {
    margin: 0;
    color: var(--muted);
  }
  .code {
    display: flex;
    gap: var(--space-2);
    justify-content: center;
    margin: 0;
  }
  .code span {
    flex: 1;
    max-width: 52px;
    height: 60px;
    display: grid;
    place-items: center;
    font-size: 30px;
    background: var(--bg);
    border: 1px solid var(--line);
    border-radius: var(--radius);
  }
  .code .gap {
    margin-left: 10px;
  }
  .wait {
    display: flex;
    align-items: center;
    gap: var(--space-3);
  }
  .bar {
    flex: 1;
    height: 4px;
    background: var(--raise);
    border-radius: 2px;
    overflow: hidden;
  }
  .bar div {
    height: 100%;
    background: var(--accent);
  }
  .phone {
    display: grid;
    grid-template-columns: auto 1fr;
    gap: var(--space-3) var(--space-4);
    align-items: center;
  }
  .phone img {
    border-radius: var(--radius); /* the code stays black on white, or cameras miss it */
  }
  .phone .muted {
    margin-top: var(--space-2);
    font-size: 13px;
  }
  .phone .label {
    grid-column: 1 / -1;
    margin: 0;
    text-transform: none;
  }
  form {
    border-top: 1px solid var(--line);
    padding-top: var(--space-5);
    display: flex;
    flex-direction: column;
    gap: var(--space-2);
  }
  label {
    margin-top: var(--space-2);
    font-size: 13px;
    color: var(--muted);
  }
  input,
  select {
    min-height: var(--target);
    box-sizing: border-box;
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg);
    padding: 0 var(--space-3);
    font: inherit;
    color: inherit;
  }
  form :global(button) {
    margin-top: var(--space-2);
  }
  .error {
    margin: 0;
  }
  .error:not(:empty) {
    background: var(--raise);
    border-radius: var(--radius-s);
    padding: var(--space-2) var(--space-3);
  }
  .error::first-letter {
    text-transform: uppercase;
  }
  .foot {
    margin: 0;
    font-size: 10px;
    line-height: 1.7;
  }
</style>
