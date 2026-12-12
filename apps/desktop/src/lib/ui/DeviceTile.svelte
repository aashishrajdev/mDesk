<script lang="ts">
  let {
    name,
    os,
    detail = "",
    linked = false,
    selected = false,
    thisDevice = false,
    dropping = false,
    onclick,
  }: {
    name: string;
    os: string;
    detail?: string;
    linked?: boolean;
    selected?: boolean;
    thisDevice?: boolean;
    dropping?: boolean; // files are being dragged over it
    onclick?: () => void;
  } = $props();
</script>

<button class="tile" class:selected class:this-device={thisDevice} class:dropping aria-pressed={selected} {onclick}>
  <span class="top">
    <span class="label os"><span class="led" class:linked aria-hidden="true"></span>{os}</span>
    {#if thisDevice}<span class="mono you">THIS DEVICE</span>{/if}
  </span>
  <span class="name">{name}</span>
  <span class="label">{detail}</span>
  {#if !thisDevice}<span class="sr-only">{linked ? "Connected" : "Not connected"}</span>{/if}
</button>

<style>
  .tile {
    width: 100%;
    height: 100%;
    box-sizing: border-box;
    display: flex;
    flex-direction: column;
    justify-content: space-between;
    gap: var(--space-2);
    padding: 14px;
    text-align: left;
    background: var(--panel);
    border: 1px solid var(--line);
    border-radius: 12px;
    cursor: pointer;
  }
  .this-device {
    background: var(--raise);
  }
  .selected {
    border: 1.5px solid var(--accent);
  }
  .dropping {
    border: 1.5px dashed var(--accent);
    background: var(--raise);
  }
  .top {
    display: flex;
    justify-content: space-between;
    align-items: center;
  }
  .os {
    display: flex;
    align-items: center;
    gap: 6px;
    font-size: 10px;
  }
  .led {
    width: 7px;
    height: 7px;
    border-radius: 50%;
    background: var(--muted);
  }
  .led.linked {
    background: var(--ok);
  }
  .you {
    font-size: 10px;
    color: var(--bg);
    background: var(--text);
    border-radius: 4px;
    padding: 2px 6px;
  }
  .name {
    font-size: 17px;
    font-weight: 600;
  }
</style>
