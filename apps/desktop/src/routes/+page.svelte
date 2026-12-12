<script lang="ts">
  import { invoke } from "@tauri-apps/api/core";
  import { listen } from "@tauri-apps/api/event";
  import { getCurrentWebview } from "@tauri-apps/api/webview";
  import Notices from "$lib/Notices.svelte";
  import Pair from "$lib/Pair.svelte";
  import Button from "$lib/ui/Button.svelte";
  import DeviceTile from "$lib/ui/DeviceTile.svelte";
  import Segmented from "$lib/ui/Segmented.svelte";
  import { KIND, linked, linkText, ms, transferText, updateNote } from "$lib/net";
  import type { Me, Nearby, NetEvent, Peer, Side, Transfer } from "$lib/net";

  let version = $state("");
  let me = $state<Me>();
  let offline = $state(""); // why networking could not start
  let peers = $state<Peer[]>([]);
  let nearby = $state<Nearby[]>([]);
  let transfers = $state<Transfer[]>([]);
  let inputError = $state<string | null>(null); // why the mouse and keyboard can't be shared
  let canType = $state(true); // whether a phone can move our pointer and type
  let mismatch = $state<Record<string, number>>({}); // peer fingerprint → its protocol version
  let selected = $state<string>(); // fingerprint whose side panel is open
  let pairing = $state(false);
  let menu = $state(false);
  let update = $state(""); // how the update goes
  let updating = $state(false);
  let pairTo = $state("");
  let unpairing = $state(false);
  let naming = $state<string>(); // the name being typed, while this device gets a new one
  let answering = $state({ key: "", text: "" }); // the notification with an open answer field
  let panelError = $state(""); // why the last action in the side panel failed
  let dropOn = $state<string>(); // fingerprint of the peer that files are dragged over
  let visible = $state(document.visibilityState === "visible");

  const unpaired = $derived(nearby.filter((n) => !peers.some((p) => p.fingerprint === n.fingerprint)));
  // Where each tile goes on the desk: next to this computer, or in the rows below it.
  const SIDES: Record<Side, string> = { above: "1 / 2", left: "2 / 1", right: "2 / 3", below: "3 / 2" };
  const loose = $derived([...peers.filter((p) => !p.input?.side), ...unpaired].map((d) => d.fingerprint));
  function place(fp: string, side?: Side | null) {
    const i = loose.indexOf(fp);
    return side ? SIDES[side] : `${4 + Math.floor(i / 3)} / ${[2, 1, 3][i % 3]}`;
  }
  const busy = $derived(transfers.some((t) => t.running));
  const sel = $derived(selected === me?.fingerprint ? me : peers.find((p) => p.fingerprint === selected));

  invoke<string>("core_version").then((v) => (version = v));
  invoke<Me>("device_info").then(
    (m) => (me = m),
    (e) => (offline = String(e)),
  );

  async function rename(e: SubmitEvent) {
    e.preventDefault();
    panelError = "";
    try {
      me!.name = await invoke<string>("rename_device", { name: naming });
      naming = undefined;
    } catch (e) {
      panelError = String(e);
    }
  }

  async function refresh() {
    type Devices = { peers: Peer[]; nearby: Nearby[]; transfers: Transfer[]; inputError: string | null; canType: boolean };
    ({ peers, nearby, transfers, inputError, canType } = await invoke<Devices>("devices"));
  }

  // Live link status: re-read every 2 s while the window is visible, and faster while files move.
  $effect(() => {
    if (!me || !visible) return;
    refresh();
    const timer = setInterval(refresh, busy ? 250 : 2000);
    return () => clearInterval(timer);
  });

  $effect(() => {
    const off = listen<NetEvent>("net", async ({ payload: e }) => {
      await refresh(); // first, so a new peer's panel has the peer to show
      const fp = e.fingerprint ?? "";
      if (e.type === "versionMismatch") mismatch[fp] = e.theirs ?? 0;
      if (e.type === "connected") delete mismatch[fp];
      if (e.type === "paired") open(fp);
      if (e.type === "answer") answer();
    });
    answer(); // clicked while this window was closed
    return () => void off.then((stop) => stop());
  });

  // The webview only gets file paths from this event, never from the page's own drop events.
  $effect(() => {
    const off = getCurrentWebview().onDragDropEvent(({ payload: e }) => {
      if (e.type === "leave") return void (dropOn = undefined);
      const { x, y } = e.position.toLogical(devicePixelRatio);
      const fp = document.elementFromPoint(x, y)?.closest<HTMLElement>("[data-peer]")?.dataset.peer;
      dropOn = e.type === "drop" ? undefined : fp;
      if (e.type === "drop" && fp) {
        open(fp);
        act("send_files", fp, { paths: e.paths });
      }
    });
    return () => void off.then((stop) => stop());
  });

  /** Opens the notification that was clicked, ready to be answered. */
  async function answer() {
    const asked = await invoke<[string, string, string] | null>("asked_answer");
    if (!asked) return;
    open(asked[0]);
    answering = { key: asked[1], text: asked[2] };
  }

  function open(fp?: string) {
    pairing = false;
    panelError = "";
    selected = fp;
  }

  function pairWith(fp = unpaired[0]?.fingerprint ?? "") {
    selected = undefined;
    pairTo = fp;
    pairing = true;
  }

  /** Runs a command on a peer, then shows what is really in effect. */
  async function act(command: string, fingerprint: string, args = {}) {
    panelError = "";
    try {
      await invoke(command, { fingerprint, ...args });
    } catch (e) {
      panelError = String(e);
    }
    await refresh();
  }

  async function unpair(fp: string) {
    unpairing = true;
    await act("unpair", fp); // the "unpaired" event then closes the panel
    unpairing = false;
  }

  async function checkForUpdates() {
    updating = true;
    update = "Looking…";
    try {
      const found = await invoke<string | null>("find_update");
      update = found ? `Installing mDesk ${found}. mDesk starts again when it is ready.` : "This is the newest version.";
      if (found) return await invoke("install_update"); // and mDesk is gone
    } catch (e) {
      update = String(e);
    }
    updating = false;
  }

  // Moves focus into a panel when it opens, and back to what opened it when it closes.
  function focusIn(panel: HTMLElement) {
    const opener = document.activeElement as HTMLElement | null;
    panel.focus();
    return () => opener?.focus();
  }
</script>

{#snippet cross()}
  <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
    <path d="M2 2l10 10M12 2L2 12" stroke="currentColor" stroke-width="1.6" />
  </svg>
{/snippet}

<svelte:window onkeydown={(e) => e.key === "Escape" && (menu ? (menu = false) : open())} />
<svelte:document onvisibilitychange={() => (visible = document.visibilityState === "visible")} />

<header>
  <button class="logo" aria-label="Menu" aria-expanded={menu} onclick={() => (menu = !menu)}>
    <img src="/icon.svg" width="32" height="32" alt="" />
  </button>
  <span class="brand">mDesk</span>
  <span class="label chip">core {version}</span>
  <span class="push"></span>
  <Button variant="primary" disabled={!me} onclick={() => pairWith()}>Pair a device</Button>
</header>

<div class="row">
  {#if menu}
    <aside class="menu" aria-labelledby="menu-title" tabindex="-1" {@attach focusIn}>
      <button class="close" aria-label="Close menu" onclick={() => (menu = false)}>{@render cross()}</button>
      <div>
        <div class="label">Version {version}</div>
        <h2 id="menu-title">mDesk</h2>
      </div>
      <Button variant="primary" disabled={updating} onclick={checkForUpdates}>Check for updates</Button>
      {#if update}<p class="error" role="status">{update}</p>{/if}
      {#if me?.kind === "mac"}
        <p class="label">After an update, macOS asks again for Accessibility and Screen Recording.</p>
      {/if}
    </aside>
  {/if}
  <main class="dots">
    <div class="label">01 / Your desk</div>
    <h1>Your desk</h1>
    <p>Computers running mDesk on this network show up here. Click one to pair it, or drop files on it to send them. Phones and tablets join through Pair a device.</p>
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
        {@const t = transfers.find((t) => t.peer === p.fingerprint && (t.running || t.failed))}
        <div class="slot" data-peer={p.fingerprint} style:grid-area={place(p.fingerprint, p.input?.side)}>
          <DeviceTile
            name={p.name}
            os={KIND[p.kind]}
            detail={mismatch[p.fingerprint]
              ? "Update mDesk"
              : t
                ? transferText(t)
                : linkText(p)}
            linked={linked(p)}
            dropping={dropOn === p.fingerprint}
            selected={selected === p.fingerprint}
            onclick={() => open(p.fingerprint)}
          />
        </div>
      {/each}
      {#each unpaired as n (n.fingerprint)}
        <div class="slot" style:grid-area={place(n.fingerprint)}>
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
      <button class="close" aria-label="Close panel" onclick={() => open()}>{@render cross()}</button>
      {#if pairing && me}
        <Pair {me} devices={unpaired} bind:to={pairTo} />
      {:else if sel}
        <div>
          <div class="label">02 / {sel === me ? "This device" : "Paired"}</div>
          <h2 id="panel-title">{sel.name}</h2>
        </div>
        {#if sel === me}
          {#if naming === undefined}
            <Button onclick={() => (naming = me!.name)}>Edit name</Button>
          {:else}
            <form class="name" onsubmit={rename}>
              <label for="name">Name of this device</label>
              <input id="name" maxlength="40" autocomplete="off" bind:value={naming} {@attach (field) => field.select()} />
              <div>
                <Button variant="primary" type="submit" disabled={!naming.trim()}>Save</Button>
                <Button variant="quiet" type="button" onclick={() => ((naming = undefined), (panelError = ""))}>Cancel</Button>
              </div>
              {#if panelError}<p class="error" role="alert">{panelError}</p>{/if}
            </form>
          {/if}
        {/if}
        <dl class="stats">
          <div><dt class="label">Kind</dt><dd class="mono">{KIND[sel.kind]}</dd></div>
          {#if "rtt" in sel && !sel.web}
            <div><dt class="label">Latency</dt><dd class="mono">{sel.rtt == null ? "–" : ms(sel.rtt)}</dd></div>
          {/if}
        </dl>
        <p class="label">Address {sel.addr ?? "unknown"}</p>
        {#if mismatch[sel.fingerprint] && me}
          <p class="error">{updateNote(sel.name, mismatch[sel.fingerprint], me.version)}</p>
        {/if}
        {#if "clipboard" in sel}
          {#if sel.input}
            {@const { side, ready } = sel.input}
            <div class="setting">
              <label for="side">Share mouse and keyboard</label>
              <select
                id="side"
                disabled={sel.rtt == null && !side}
                bind:value={() => side ?? "", (side) => act("set_side", sel.fingerprint, { side: side || null })}
              >
                <option value="">Off</option>
                <option value="left">On the left</option>
                <option value="right">On the right</option>
                <option value="above">Above</option>
                <option value="below">Below</option>
              </select>
            </div>
            {#if side && inputError}
              <p class="error" role="alert">{inputError}</p>
              {#if me?.kind === "mac"}
                <Button onclick={() => invoke("input_permissions", { request: true })}>Open System Settings</Button>
              {/if}
            {:else if side && sel.rtt != null && !ready}
              <p class="error">
                {sel.name} can't take the mouse yet. Open mDesk there{sel.kind === "android" ? " and switch on Mouse and keyboard." : " to see why."}
              </p>
            {:else if side}
              <p class="label">Push the pointer past that edge of the screen. Ctrl+Alt+Esc brings it back.</p>
            {/if}
          {/if}
          {#if !canType && (sel.web || ["android", "iphone", "ipad"].includes(sel.kind))}
            <p class="error">
              To let {sel.name} move the pointer, allow mDesk in System Settings, under Accessibility (Device Control and Data
              Access on macOS 27). Is it on already? Remove it with the minus button and add it again, because macOS asks
              again after an update.
            </p>
            <Button onclick={() => invoke("input_permissions", { request: true })}>Open System Settings</Button>
          {/if}
          {#if sel.kind === "android" && !sel.web}
            <Button variant="primary" disabled={sel.rtt == null} onclick={() => act("open_screen", sel.fingerprint)}>
              Show its screen
            </Button>
          {/if}
          {#if sel.extra}
            <div class="setting">
              <span>Used as an extra screen</span>
              <Button onclick={() => act("stop_extra", sel.fingerprint)}>Stop</Button>
            </div>
            <p class="label">Place it in System Settings, Displays.</p>
          {:else if me?.kind === "mac" && ["ipad", "iphone", "android"].includes(sel.kind) && !sel.web && sel.rtt != null}
            <p class="label">To use it as an extra screen, open mDesk on {sel.name} and tap Extra screen.</p>
          {/if}
          <div class="setting">
            <span>Share clipboard</span>
            <Segmented
              label="Share clipboard with {sel.name}"
              bind:on={() => sel.clipboard, (on) => act("share_clipboard", sel.fingerprint, { on })}
            />
          </div>
          {@const moved = transfers.filter((t) => t.peer === sel.fingerprint)}
          <Button disabled={!sel.web && sel.rtt == null} onclick={() => act("pick_files", sel.fingerprint)}>Send files…</Button>
          {#if sel.web?.waiting}<p class="label">{linkText(sel)}: open mDesk on {sel.name}, then Files and text.</p>{/if}
          {#each moved as t (t.incoming)}
            <div class="transfer">
              <p aria-live={t.running ? "off" : "polite"}>{transferText(t)}</p>
              {#if t.running}
                <progress aria-label={transferText(t)} max="100" value={t.percent ?? undefined}></progress>
              {/if}
              {#if t.error}<p class="error">{t.error}</p>{/if}
              {#if t.incoming}<p class="label">Saved in Downloads/mDesk</p>{/if}
            </div>
          {/each}
          {#if moved.length || sel.web?.waiting}
            <Button variant="quiet" onclick={() => act("stop_transfers", sel.fingerprint)}>
              {moved.some((t) => t.running) ? "Cancel transfers" : "Clear"}
            </Button>
          {/if}
        {/if}
        {#if "notices" in sel && sel.kind === "android" && !sel.web}
          <Notices fingerprint={selected!} name={sel.name} bind:answering />
        {/if}
        {#if sel !== me}
          {#if panelError}<p class="error" role="alert">{panelError}</p>{/if}
          <span class="push"></span>
          <Button variant="danger" disabled={unpairing} onclick={() => unpair(sel.fingerprint)}>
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
  .logo {
    display: grid;
    padding: 0;
    background: none;
    border: 0;
    border-radius: var(--radius);
    cursor: pointer;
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
    display: grid;
    grid-template-columns: minmax(0, 220px) minmax(0, 260px) minmax(0, 220px);
    align-items: center;
    justify-content: center;
    gap: var(--space-4);
    margin-top: 40px;
  }
  .slot {
    width: 100%;
    max-width: 220px;
    height: 140px;
    justify-self: center;
  }
  .slot.me {
    grid-area: 2 / 2;
    max-width: none;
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
  .menu {
    width: 280px;
    border-left: 0;
    border-right: 1px solid var(--line);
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
    flex: none; /* or a full panel squeezes it flat */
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
  .name,
  .name div {
    display: grid;
    gap: var(--space-2);
  }
  .name div {
    grid-template-columns: 1fr auto;
  }
  .name input {
    min-width: 0;
    min-height: var(--target);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg);
    padding: 0 var(--space-3);
  }
  .setting {
    display: flex;
    align-items: center;
    justify-content: space-between;
  }
  select {
    min-height: var(--target);
    border: 1px solid var(--line);
    border-radius: var(--radius);
    background: var(--bg);
    padding: 0 var(--space-3);
    font: inherit;
    color: inherit;
  }
  .transfer {
    display: grid;
    gap: var(--space-2);
  }
  progress {
    width: 100%;
    height: 4px;
    appearance: none;
    border: 0;
  }
  progress::-webkit-progress-bar {
    background: var(--line);
    border-radius: 2px;
  }
  progress::-webkit-progress-value {
    background: var(--accent);
    border-radius: 2px;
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
