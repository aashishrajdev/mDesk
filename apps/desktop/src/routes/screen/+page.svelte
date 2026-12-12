<script lang="ts">
  // A phone's screen in a window of its own. The mouse is a finger on it, and typing goes to the phone.
  import { Channel, invoke } from "@tauri-apps/api/core";
  import { getCurrentWindow, LogicalSize } from "@tauri-apps/api/window";
  import Button from "$lib/ui/Button.svelte";
  import { h264 } from "$lib/h264";

  const fingerprint = location.search.slice(1);
  let canvas = $state<HTMLCanvasElement>();
  let shown = $state(false); // a picture is on the canvas
  let note = $state("Look at your phone: it asks whether this computer may see its screen.");
  let decoder: VideoDecoder | undefined;
  let size = "";
  let dim = $state(localStorage.dim === "1"); // the phone's own screen stays dark

  let loud = $state(localStorage.sound === "1"); // its sound plays here, and not on the phone
  let audio: AudioContext | undefined;
  let next = 0; // when the next part of it plays

  const fail = (e: unknown) => ((shown = false), (note = String(e)));

  async function watch() {
    const screen = new Channel<ArrayBuffer>();
    screen.onmessage = picture;
    await invoke("watch_screen", { fingerprint, screen, sound: loud }).catch(fail);
  }

  function draw(frame: VideoFrame) {
    if (canvas) {
      if (canvas.width !== frame.displayWidth || canvas.height !== frame.displayHeight) {
        canvas.width = frame.displayWidth;
        canvas.height = frame.displayHeight;
      }
      canvas.getContext("2d")?.drawImage(frame, 0, 0);
      shown = true;
    }
    frame.close();
  }

  // `SoundSender` in the core says how it comes.
  function play(sound: Int16Array) {
    if (!loud) return;
    audio ??= new AudioContext({ sampleRate: 48000, latencyHint: "interactive" });
    const part = audio.createBuffer(2, sound.length / 2, 48000);
    for (const side of [0, 1]) part.getChannelData(side).forEach((_, i, to) => (to[i] = sound[i * 2 + side] / 32768));
    // 60 ms ahead, so that a late part is no gap. More than 120 ms, and lips would move before the words.
    if (next < audio.currentTime) next = audio.currentTime + 0.06;
    if (next > audio.currentTime + 0.12) return;
    const source = audio.createBufferSource();
    source.buffer = part;
    source.connect(audio.destination);
    source.start(next);
    next += part.duration;
  }

  function listen() {
    loud = !loud;
    localStorage.sound = loud ? "1" : "";
    audio?.resume();
    watch();
  }

  // The layout is in phones.rs, `pack`.
  function picture(message: ArrayBuffer) {
    if (!message.byteLength) {
      shown = false;
      size = "";
      note = "The phone stopped showing its screen.";
      return;
    }
    const head = new DataView(message);
    if (head.getUint8(0) === 2) return play(new Int16Array(message.slice(1)));
    const [key, width, height] = [head.getUint8(0) === 1, head.getUint16(1), head.getUint16(3)];
    const data = new Uint8Array(message, 13);
    if (key && (size !== `${width}x${height}` || decoder?.state !== "configured")) {
      if (!("VideoDecoder" in window)) return fail("This computer's web view can't play video.");
      const turned = size && size !== `${width}x${height}`;
      if (!size || turned) fit(width, height);
      if (!size && dim) touch({ dim });
      size = `${width}x${height}`;
      if (decoder && decoder.state !== "closed") decoder.close();
      decoder = new VideoDecoder({ output: draw, error: () => watch() });
      decoder.configure({ codec: h264(data), codedWidth: width, codedHeight: height, optimizeForLatency: true });
    }
    if (decoder?.state !== "configured") return;
    decoder.decode(new EncodedVideoChunk({ type: key ? "key" : "delta", timestamp: Number(head.getBigUint64(5)), data }));
  }

  /** Gives the window the phone's shape. */
  function fit(width: number, height: number) {
    const scale = Math.min((window.screen.availHeight - 160) / height, (window.screen.availWidth - 80) / width, 1);
    getCurrentWindow().setSize(new LogicalSize(Math.round(width * scale), Math.round(height * scale) + 53));
  }

  watch();

  $effect(() => void (localStorage.dim = dim ? "1" : ""));

  // ---- A finger

  let stroke: { points: [number, number][]; from: number } | undefined;

  const touch = (touch: unknown) => void invoke("touch_screen", { fingerprint, touch }).catch(() => {});

  function at(e: MouseEvent): [number, number] {
    const box = canvas!.getBoundingClientRect();
    const share = (v: number) => Math.min(Math.max(v, 0), 1);
    return [share((e.clientX - box.left) / box.width), share((e.clientY - box.top) / box.height)];
  }
  function down(e: PointerEvent) {
    if (e.button !== 0) return;
    canvas!.setPointerCapture(e.pointerId);
    canvas!.focus();
    stroke = { points: [at(e)], from: e.timeStamp };
  }
  function move(e: PointerEvent) {
    stroke?.points.push(at(e));
  }
  // shortcut: the phone gets a stroke when it is finished, so a drag only moves there after you let go;
  // send it in pieces when someone wants to draw or play.
  function up(e: PointerEvent) {
    if (!stroke) return;
    // The phone takes a limited number of points, and 60 describe any swipe.
    const step = Math.ceil(stroke.points.length / 60);
    const points = stroke.points.filter((_, i) => i % step === 0);
    const far = points.some(([x, y]) => Math.abs(x - points[0][0]) + Math.abs(y - points[0][1]) > 0.01);
    if (far) points.push(at(e));
    touch({ stroke: [far ? points : [points[0]], Math.min(Math.max(Math.round(e.timeStamp - stroke.from), 40), 5000)] });
    stroke = undefined;
  }

  // A wheel turns into short swipes, one at a time.
  let wheel = 0;
  let turning = 0;
  function scroll(e: WheelEvent) {
    e.preventDefault();
    wheel += e.deltaY / canvas!.clientHeight;
    const [x] = at(e);
    if (!turning) {
      turning = window.setTimeout(() => {
        const way = Math.min(Math.max(wheel, -0.7), 0.7);
        [wheel, turning] = [0, 0];
        if (Math.abs(way) > 0.005) touch({ stroke: [[[x, 0.5 + way / 2], [x, 0.5 - way / 2]], 120] });
      }, 120);
    }
  }

  function key(e: KeyboardEvent) {
    const simple: Record<string, string> = { Backspace: "backspace", Enter: "enter", Escape: "back" };
    if (e.metaKey || e.ctrlKey || e.isComposing) return;
    if (simple[e.key]) touch(simple[e.key]);
    else if (e.key.length === 1) touch({ text: e.key });
    else return;
    e.preventDefault();
  }
</script>

<main>
  {#if !shown}
    <div class="note">
      <p role="status">{note}</p>
      <Button onclick={() => ((note = "Look at your phone and allow it."), watch())}>Ask again</Button>
    </div>
  {/if}
  <canvas
    bind:this={canvas}
    class:shown
    tabindex="0"
    aria-label="The phone's screen. Click to tap, drag to swipe, type to write."
    onpointerdown={down}
    onpointermove={move}
    onpointerup={up}
    onwheel={scroll}
    onkeydown={key}
  ></canvas>
</main>
<nav aria-label="Phone buttons">
  <Button variant="quiet" onclick={() => touch("back")}>Back</Button>
  <Button variant="quiet" onclick={() => touch("home")}>Home</Button>
  <Button variant="quiet" onclick={() => touch("recents")}>Recents</Button>
  <Button variant="quiet" onclick={listen}>{loud ? "Sound on phone" : "Sound here"}</Button>
  <Button variant="quiet" onclick={() => touch({ dim: (dim = !dim) })}>{dim ? "Light up phone" : "Dim phone"}</Button>
</nav>

<style>
  main {
    height: calc(100vh - 53px);
    display: grid;
    place-items: center;
  }
  main > * {
    grid-area: 1 / 1;
  }
  canvas {
    max-width: 100%;
    max-height: calc(100vh - 53px);
    visibility: hidden;
    touch-action: none;
  }
  canvas.shown {
    visibility: visible;
  }
  .note {
    display: grid;
    gap: var(--space-4);
    justify-items: center;
    max-width: 260px;
    text-align: center;
  }
  .note p {
    margin: 0;
  }
  nav {
    display: flex;
    justify-content: space-around;
    height: 52px;
    align-items: center;
    gap: var(--space-1);
    padding: 0 var(--space-1);
    border-top: 1px solid var(--line);
    background: var(--panel);
  }
  nav :global(button) {
    padding: 0 var(--space-2);
  }
</style>
