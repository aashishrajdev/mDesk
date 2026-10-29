<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import Pair from "$lib/Pair.svelte";
  import Button from "$lib/ui/Button.svelte";
  import DeviceTile from "$lib/ui/DeviceTile.svelte";
  import { KIND, ms, updateNote, type Me, type Nearby, type NetEvent, type Peer } from "$lib/net";

  let version = $state("");
  let me = $state<Me>();
  let offline = $state(""); // why networking could not start
  let peers = $state<Peer[]>([]);
  let nearby = $state<Nearby[]>([]);
  let mismatch = $state<Record<string, number>>({}); // peer fingerprint → its protocol version
  let selected = $state<string>(); // fingerprint whose side panel is open
  let pairing = $state(false);
  let pairTo = $state("");
  let unpairing = $state(false);
  let unpairError = $state("");
  let visible = $state(document.visibilityState === "visible");

  const unpaired = $derived(nearby.filter((n) => !peers.some((p) => p.fingerprint === n.fingerprint)));
  const sel = $derived(selected === me?.fingerprint ? me : peers.find((p) => p.fingerprint === selected));

  invoke<string>("core_version").then((v) => (version = v));
  invoke<Me>("device_info").then(
    (m) => (me = m),
    (e) => (offline = String(e)),
  );

  async function refresh() {
    ({ peers, nearby } = await invoke<{ peers: Peer[]; nearby: Nearby[] }>("devices"));
  }

  // Live link status: re-read every 2 s while the window is visible.
  $effect(() => {
    if (!me || !visible) return;
    refresh();
    const timer = setInterval(refresh, 2000);
    return () => clearInterval(timer);
  });

  $effect(() => {
    const off = listen<NetEvent>("net", async ({ payload: e }) => {
      await refresh(); // first, so a new peer's panel has the peer to show
      const fp = e.fingerprint ?? "";
      if (e.type === "versionMismatch") mismatch[fp] = e.theirs ?? 0;
      if (e.type === "connected") delete mismatch[fp];
      if (e.type === "paired") open(fp);
    });
    return () => void off.then((stop) => stop());
  });

  function open(fp?: string) {
    pairing = false;
    unpairError = "";
    selected = fp;
  }

  function pairWith(fp = unpaired[0]?.fingerprint ?? "") {
    selected = undefined;
    pairTo = fp;
    pairing = true;
  }

  async function unpair(fp: string) {
    unpairing = true;
    unpairError = "";
    try {
      await invoke("unpair", { fingerprint: fp }); // the "unpaired" event then closes the panel
    } catch (e) {
      unpairError = String(e);
    }
    unpairing = false;
  }

  // Moves focus into a panel when it opens, and back to what opened it when it closes.
  function focusIn(panel: HTMLElement) {
    const opener = document.activeElement as HTMLElement | null;
    panel.focus();
    return () => opener?.focus();
  }
</script>

<svelte:window onkeydown={(e) => e.key === "Escape" && open()} />
<svelte:document onvisibilitychange={() => (visible = document.visibilityState === "visible")} />

<header>
  <svg width="22" height="22" viewBox="0 0 22 22" aria-hidden="true">
    <rect x="1" y="4" width="14" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.6" />
    <rect x="12" y="8" width="9" height="10" rx="2" fill="var(--accent)" />
  </svg>
  <span class="brand">mDesk</span>
  <span class="label chip">core {version}</span>
  <span class="push"></span>
  <Button variant="primary" disabled={!me} onclick={() => pairWith()}>Pair a device</Button>
</header>

<div class="row">
  <main class="dots">
    <div class="label">01 / Your desk</div>
    <h1>Your desk</h1>
    <p>Computers running mDesk on this network show up here. Click one to pair it or see its link.</p>
    {#if offline}<p class="error" role="alert">{offline}</p>{/if}

    <div class="tiles">
      {#if me}
        <div class="slot me">
          <DeviceTile
            name={me.name}
            os={KIND[me.kind]}
            detail="You are here"
            linked
            thisDevice
            selected={selected === me.fingerprint}
            onclick={() => open(me?.fingerprint)}
          />
        </div>
      {/if}
      {#each peers as p (p.fingerprint)}
        <div class="slot">
          <DeviceTile
            name={p.name}
            os={KIND[p.kind]}
            detail={mismatch[p.fingerprint] ? "Update mDesk" : p.rtt == null ? "Not connected" : ms(p.rtt)}
            linked={p.rtt != null}
            selected={selected === p.fingerprint}
            onclick={() => open(p.fingerprint)}
          />
        </div>
      {/each}
      {#each unpaired as n (n.fingerprint)}
        <div class="slot">
          <DeviceTile
            name={n.name}
            os={KIND[n.kind]}
            detail={n.version === me?.version ? "Nearby · click to pair" : "Update mDesk"}
            selected={pairing && pairTo === n.fingerprint}
            onclick={() => pairWith(n.fingerprint)}
          />
        </div>
      {/each}
    </div>
  </main>

  {#if (pairing && me) || sel}
    <aside aria-labelledby="panel-title" tabindex="-1" {@attach focusIn}>
      <button class="close" aria-label="Close panel" onclick={() => open()}>
        <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
          <path d="M2 2l10 10M12 2L2 12" stroke="currentColor" stroke-width="1.6" />
        </svg>
      </button>
      {#if pairing && me}
        <Pair {me} devices={unpaired} bind:to={pairTo} />
      {:else if sel}
        <div>
          <div class="label">02 / {sel === me ? "This device" : "Paired"}</div>
          <h2 id="panel-title">{sel.name}</h2>
        </div>
        <dl class="stats">
          <div><dt class="label">Kind</dt><dd class="mono">{KIND[sel.kind]}</dd></div>
          {#if "rtt" in sel}
            <div><dt class="label">Latency</dt><dd class="mono">{sel.rtt == null ? "–" : ms(sel.rtt)}</dd></div>
          {/if}
        </dl>
        <p class="label">Address {sel.addr ?? "unknown"}</p>
        {#if mismatch[sel.fingerprint] && me}
          <p class="error">{updateNote(sel.name, mismatch[sel.fingerprint], me.version)}</p>
        {/if}
        {#if sel !== me}
          {#if unpairError}<p class="error" role="alert">{unpairError}</p>{/if}
          <span class="push"></span>
          <Button variant="quiet" disabled={unpairing} onclick={() => unpair(sel.fingerprint)}>
            {unpairing ? "Unpairing…" : `Unpair ${sel.name}`}
          </Button>
        {/if}
      {/if}
    </aside>
  {/if}
</div>

<style>
  header {
    display: flex;
    align-items: center;
    gap: 10px;
    padding: 12px 20px;
    border-bottom: 1px solid var(--line);
  }
  .brand {
    font-weight: 600;
    font-size: 17px;
  }
  .chip {
    border: 1px solid var(--line);
    border-radius: var(--radius-s);
    padding: 3px 7px;
  }
  .push {
    flex: 1;
  }
  .row {
    display: flex;
    height: calc(100vh - 69px);
  }
  main {
    flex: 1;
    min-width: 0;
    overflow: auto;
    padding: 24px 28px;
  }
  h1 {
    margin: 6px 0;
    font-size: 30px;
    font-weight: 600;
    letter-spacing: -0.02em;
  }
  main > p {
    margin: 0;
    max-width: 420px;
    color: var(--muted);
  }
  .tiles {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: center;
    gap: var(--space-4);
    margin-top: 56px;
  }
  .slot {
    width: 220px;
    height: 140px;
  }
  .slot.me {
    width: 260px;
    height: 166px;
  }
  aside {
    position: relative;
    width: 380px;
    flex: none;
    box-sizing: border-box;
    overflow: auto;
    padding: 24px;
    display: flex;
    flex-direction: column;
    gap: 20px;
    background: var(--panel);
    border-left: 1px solid var(--line);
  }
  .close {
    position: absolute;
    top: 12px;
    right: 12px;
    width: var(--target);
    height: var(--target);
    display: grid;
    place-items: center;
    background: transparent;
    border: 0;
    border-radius: var(--radius);
    color: var(--muted);
    cursor: pointer;
  }
  h2 {
    margin: 6px 0 0;
    font-size: 24px;
    font-weight: 600;
    letter-spacing: -0.01em;
  }
  .stats {
    display: grid;
    grid-auto-flow: column;
    grid-auto-columns: minmax(0, 1fr);
    gap: 1px;
    margin: 0;
    background: var(--line);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    overflow: hidden;
  }
  .stats div {
    background: var(--panel);
    padding: 10px 12px;
  }
  .stats dd {
    margin: 4px 0 0;
    font-size: 20px;
  }
  aside p {
    margin: 0;
  }
  .error {
    background: var(--raise);
    border-radius: var(--radius-s);
    padding: var(--space-2) var(--space-3);
  }
  .error::first-letter {
    text-transform: uppercase;
  }
  aside :global(button.quiet) {
    align-self: flex-start;
  }
</style>
