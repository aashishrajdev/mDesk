<script lang="ts">
  // Task 22: throwaway WebCodecs H.264 check. Open /decode-test in each OS's webview, record the verdict, then delete this folder.
  const W = 1920, H = 1080, FRAMES = 120;
  const CODECS = {
    "H.264 Baseline": "avc1.42E01F",
    "H.264 Main": "avc1.4D401F",
    "H.264 High": "avc1.640028",
    "HEVC (info only)": "hvc1.1.6.L120.90",
  };
  const MODES: HardwareAcceleration[] = ["prefer-hardware", "prefer-software"];

  let lines = $state<string[]>([]);
  let verdict = $state("running…");
  let copied = $state("");
  const log = (s: string) => lines.push(s);

  async function encode() {
    // Level 4.0 variants: level 3.1 (…1F) is too small for a 1080p encoder. annexb first: that is what the phone will send.
    for (const codec of ["avc1.42E028", "avc1.4D4028", "avc1.640028"]) {
      for (const format of ["annexb", "avc"] as const) {
        const config: VideoEncoderConfig = { codec, width: W, height: H, bitrate: 8_000_000, framerate: 60, latencyMode: "realtime", avc: { format } };
        if (!(await VideoEncoder.isConfigSupported(config).catch(() => null))?.supported) continue;
        const chunks: EncodedVideoChunk[] = [];
        let decoderConfig: VideoDecoderConfig = { codec, codedWidth: W, codedHeight: H };
        const enc = new VideoEncoder({
          output: (c, meta) => {
            chunks.push(c);
            if (meta?.decoderConfig) decoderConfig = meta.decoderConfig;
          },
          error: (e) => log(`encoder error: ${e}`),
        });
        enc.configure(config);
        const canvas = document.createElement("canvas"); // not OffscreenCanvas: older WebKitGTK lacks it
        canvas.width = W;
        canvas.height = H;
        const ctx = canvas.getContext("2d")!;
        ctx.font = "120px sans-serif";
        for (let i = 0; i < FRAMES; i++) {
          ctx.fillStyle = `hsl(${i * 3}, 60%, 35%)`;
          ctx.fillRect(0, 0, W, H);
          ctx.fillStyle = "white";
          ctx.fillRect(i * 14, 440 + 200 * Math.sin(i / 8), 200, 200);
          ctx.fillText(`frame ${i}`, 100, 200);
          const frame = new VideoFrame(canvas, { timestamp: i * 16_667 });
          enc.encode(frame, { keyFrame: i === 0 });
          frame.close();
          while (enc.encodeQueueSize > 2) await new Promise((r) => setTimeout(r, 1));
        }
        await enc.flush();
        enc.close();
        log(`encode: ${chunks.length}/${FRAMES} frames, ${codec}, format=${format}`);
        return { chunks, decoderConfig };
      }
    }
    log("encode: no supported H.264 encoder config");
  }

  async function decode(chunks: EncodedVideoChunk[], config: VideoDecoderConfig, hardwareAcceleration: HardwareAcceleration) {
    const sent = new Map<number, number>();
    const times: number[] = [];
    let wake = () => {};
    let error = "";
    const dec = new VideoDecoder({
      output: (f) => {
        times.push(performance.now() - (sent.get(f.timestamp) ?? NaN));
        f.close();
        wake();
      },
      error: (e) => {
        error = String(e);
        wake();
      },
    });
    try {
      dec.configure({ ...config, hardwareAcceleration });
      for (const c of chunks) {
        if (error) break;
        // One chunk at a time, so the time is per-frame latency as in live streaming; 200 ms cap if the decoder holds frames.
        const out = new Promise<void>((r) => {
          wake = r;
          setTimeout(r, 200);
        });
        sent.set(c.timestamp, performance.now());
        dec.decode(c);
        await out;
      }
      if (!error) await dec.flush();
    } catch (e) {
      error ||= String(e);
    }
    if (dec.state !== "closed") dec.close();
    times.sort((a, b) => a - b);
    const avg = times.reduce((a, b) => a + b, 0) / times.length;
    const p95 = times[Math.min(times.length - 1, Math.floor(times.length * 0.95))];
    log(`decode ${hardwareAcceleration}: ${error ? `FAILED ${error}` : "ok"}, frames out ${times.length}/${chunks.length}, avg ${avg.toFixed(1)} ms, p95 ${p95?.toFixed(1)} ms`);
    return !error && times.length > 0;
  }

  async function run() {
    log(`userAgent: ${navigator.userAgent}`);
    log(`typeof VideoDecoder: ${typeof VideoDecoder}, typeof VideoEncoder: ${typeof VideoEncoder}`);
    if (typeof VideoDecoder === "undefined") return (verdict = "missing");

    let hw = false, sw = false;
    for (const [name, codec] of Object.entries(CODECS)) {
      for (const hardwareAcceleration of MODES) {
        let r: string;
        try {
          const ok = !!(await VideoDecoder.isConfigSupported({ codec, codedWidth: W, codedHeight: H, hardwareAcceleration })).supported;
          if (ok && codec.startsWith("avc1") && hardwareAcceleration === "prefer-hardware") hw = true;
          if (ok && codec.startsWith("avc1") && hardwareAcceleration === "prefer-software") sw = true;
          r = String(ok);
        } catch (e) {
          r = `error: ${e}`;
        }
        log(`isConfigSupported ${name} ${codec} ${W}x${H} ${hardwareAcceleration}: ${r}`);
      }
    }

    let suffix = " (from isConfigSupported only: round trip not testable here)";
    if (typeof VideoEncoder === "undefined") log("round trip: not testable here (no VideoEncoder)");
    else {
      try {
        const enc = await encode();
        if (enc?.chunks.length) {
          hw = await decode(enc.chunks, enc.decoderConfig, "prefer-hardware");
          sw = await decode(enc.chunks, enc.decoderConfig, "prefer-software");
          suffix = "";
        } else log("round trip: not testable here (encoder gave no frames)");
      } catch (e) {
        log(`round trip: not testable here (encode failed: ${e})`);
      }
    }
    log("note: WebKit may treat hardwareAcceleration as a hint, so prefer-hardware passing there is not proof of a hardware decoder");
    verdict = (hw ? "hardware decode works" : sw ? "software only" : "missing") + suffix;
  }

  run().catch((e) => {
    log(`error: ${e}`);
    verdict = "error, see log";
  });

  async function copy() {
    try {
      await navigator.clipboard.writeText(`${lines.join("\n")}\nverdict: ${verdict}`);
      copied = "copied";
    } catch (e) {
      copied = `copy failed (${e}): select the text and copy it by hand`;
    }
  }
</script>

<main>
  <h1>WebCodecs decode test</h1>
  <p><strong>Verdict: {verdict}</strong></p>
  <button onclick={copy}>Copy results</button> {copied}
  <pre>{lines.join("\n")}</pre>
</main>
