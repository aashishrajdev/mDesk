"use strict";
// The page for phones and tablets. Talks to web.rs, only with ordinary requests.
const $ = (id) => document.getElementById(id);

let rev = 0; // of the news we have; 0 gets an answer at once
let waiting = new AbortController();
let computer = "the computer";

// ---- Talking to the computer

async function ask(path, body) {
  let reply;
  try {
    reply = await fetch(path, body === undefined ? {} : { method: "POST", headers: { "x-mdesk": "1" }, body });
  } catch {
    throw new Error(`Can't reach the computer.${$("pair").hidden ? "" : " Show a new code on it, then try again."}`);
  }
  if (reply.status === 401) showPairing();
  if (!reply.ok) throw new Error((await reply.text()) || "That did not work.");
  return reply;
}

let toast;
function say(message) {
  $("toast").textContent = message;
  $("toast").hidden = false;
  clearTimeout(toast);
  toast = setTimeout(() => ($("toast").hidden = true), 4000);
}

const tell = (e) => say(e.message);

let following = false;
async function follow() {
  if (following) return;
  following = true;
  while (following) {
    waiting = new AbortController();
    const timer = setTimeout(() => waiting.abort(), 35_000);
    try {
      const reply = await fetch(`/state?rev=${rev}`, { signal: waiting.signal });
      if (reply.status === 401) showPairing();
      else show(await reply.json());
    } catch {
      rev = 0;
      if (!waiting.signal.aborted) {
        link("Looking for it…", false);
        await new Promise((r) => setTimeout(r, 1500));
      }
    }
    clearTimeout(timer);
  }
}

// A phone stops the page when it locks. Look again as soon as it is back.
document.addEventListener("visibilitychange", () => {
  if (document.visibilityState === "visible") {
    rev = 0;
    waiting.abort();
  }
});

// ---- Pairing

const kind = /iPhone/.test(navigator.userAgent)
  ? "iphone"
  : // An iPad says it is a Mac. No Mac has a touch screen.
    /iPad/.test(navigator.userAgent) || (/Macintosh/.test(navigator.userAgent) && navigator.maxTouchPoints > 1)
    ? "ipad"
    : /Android/.test(navigator.userAgent)
      ? "android"
      : "browser";

async function myName() {
  // Chrome on Android knows the model.
  const model = (await navigator.userAgentData?.getHighEntropyValues(["model"]).catch(() => null))?.model;
  return model || { iphone: "iPhone", ipad: "iPad", android: "Android", browser: "Browser" }[kind];
}

function showPairing() {
  following = false;
  waiting.abort();
  $("desk").hidden = $("tabs").hidden = $("link").hidden = true;
  $("computer").textContent = "mDesk";
  $("pair").hidden = false;
}

async function pair(code) {
  $("pair-error").hidden = true;
  try {
    await ask("/pair", JSON.stringify({ code, kind, name: await myName() }));
    $("code").value = "";
    rev = 0;
    follow();
  } catch (e) {
    $("pair-error").textContent = e.message;
    $("pair-error").hidden = false;
  }
}

$("pair-form").addEventListener("submit", (e) => {
  e.preventDefault();
  pair($("code").value);
});

$("forget").addEventListener("click", () => {
  if (confirm(`Forget ${computer}? You need a new code to come back.`)) {
    ask("/forget", "").then(showPairing, tell);
  }
});

// ---- What the computer says

function link(text, on) {
  $("link").hidden = false;
  if ($("link").textContent !== text) $("link").textContent = text;
  $("link").classList.toggle("on", on);
}

const size = (bytes) =>
  bytes < 1e6 ? `${Math.max(1, Math.round(bytes / 1e3))} KB` : bytes < 1e9 ? `${(bytes / 1e6).toFixed(1)} MB` : `${(bytes / 1e9).toFixed(1)} GB`;

function row(name, ...rest) {
  const li = document.createElement("li");
  li.append(Object.assign(document.createElement("span"), { textContent: name }), ...rest);
  return li;
}

function show(news) {
  rev = news.rev;
  computer = news.computer;
  $("pair").hidden = true;
  $("desk").hidden = $("tabs").hidden = false;
  $("computer").textContent = computer;
  link("Linked", true);

  const mac = news.system === "mac";
  $("alt").textContent = mac ? "Opt" : "Alt";
  $("meta").textContent = mac ? "Cmd" : news.system === "windows" ? "Win" : "Super";
  $("blocked").hidden = news.input;
  $("hint").hidden = !news.input;
  $("no-clipboard").hidden = news.clipboard;
  $("put").disabled = $("get").disabled = !news.clipboard;

  const files = news.files ?? [];
  $("no-files").hidden = files.length > 0;
  $("offers").replaceChildren(
    ...files.map((f) => {
      const save = Object.assign(document.createElement("a"), {
        className: "button",
        href: `/files/${f.id}`,
        download: f.name,
        textContent: f.taken ? "Save again" : `Save · ${size(f.size)}`,
      });
      save.setAttribute("aria-label", `Save ${f.name}`);
      return row(f.name, save);
    }),
  );
  const fresh = files.filter((f) => !f.taken).length;
  $("badge").hidden = !fresh;
  $("badge").textContent = fresh;
}

$("tabs").addEventListener("click", (e) => {
  const tab = e.target.closest("button")?.dataset.tab;
  if (!tab) return;
  $("desk").dataset.tab = tab;
  for (const b of $("tabs").children) b.setAttribute("aria-current", b.dataset.tab === tab);
});

// ---- Files and text

// One after another, so a phone on weak Wi-Fi finishes some rather than none.
let uploads = Promise.resolve();
$("files").addEventListener("change", () => {
  for (const file of $("files").files) {
    const state = Object.assign(document.createElement("span"), { className: "label", textContent: "Waiting" });
    const bar = Object.assign(document.createElement("progress"), { max: 1, value: 0 });
    bar.setAttribute("aria-label", file.name);
    $("sent").prepend(row(file.name, state, bar));
    uploads = uploads.then(() => upload(file, state, bar));
  }
  $("files").value = ""; // so the same file can be picked again
});

function upload(file, state, bar) {
  return new Promise((done) => {
    const request = new XMLHttpRequest(); // fetch can't tell how far an upload is
    request.open("POST", `/files?name=${encodeURIComponent(file.name)}`);
    request.setRequestHeader("x-mdesk", "1");
    request.upload.onprogress = (e) => {
      bar.value = e.loaded / (e.total || 1);
      state.textContent = `${Math.round(bar.value * 100)}%`;
    };
    request.onloadend = () => {
      bar.remove();
      state.textContent = request.status === 204 ? "Sent" : "Not sent";
      if (request.status !== 204) say(request.responseText || `${file.name} was not sent.`);
      done();
    };
    request.send(file);
  });
}

$("put").addEventListener("click", () => {
  if ($("text").value) ask("/text", $("text").value).then(() => say(`Now on the clipboard of ${computer}.`), tell);
});

$("get").addEventListener("click", async () => {
  try {
    const text = await (await ask("/text")).text();
    if (!text) return say(`There is no text on the clipboard of ${computer}.`);
    $("text").value = text;
    // The browser may refuse this after a slow answer. Then it is at least selected.
    await navigator.clipboard.writeText(text).then(
      () => say("Copied here."),
      () => $("text").select(),
    );
  } catch (e) {
    tell(e);
  }
});

// ---- Trackpad

const SLOP = 8; // a finger is never quite still
const TAP = 300; // ms
const BACKSPACE = 14;
const ENTER = 28;

let acts = [];
let sending = false;

function push(act) {
  const last = acts.at(-1);
  if (act.text && last?.text) last.text += act.text;
  else if (act.move && last?.move) act.move.forEach((d, i) => (last.move[i] += d));
  else if (act.scroll && last?.scroll) act.scroll.forEach((d, i) => (last.scroll[i] += d));
  else acts.push(act);
  send();
}

// One request at a time keeps the order. What happens meanwhile goes together in the next.
async function send() {
  if (sending) return;
  sending = true;
  while (acts.length) {
    const batch = JSON.stringify(acts);
    acts = [];
    await ask("/input", batch).catch((e) => {
      acts = []; // late clicks would land anywhere
      tell(e);
    });
  }
  sending = false;
}

const down = new Set(); // mouse buttons
function press(button, pressed) {
  if (pressed === down.has(button)) return;
  if (pressed) down.add(button);
  else down.delete(button);
  push({ [pressed ? "down" : "up"]: button });
}

// The computer lets go of a button when it hears nothing for 3 seconds.
setInterval(() => down.size && !sending && ask("/input", "[]").catch(() => {}), 1000);

const fingers = new Map();
let gesture = {};
let lastTap = -TAP;
let rest = [0, 0]; // scrolled less than a pixel
let speed = Number(localStorage.getItem("speed")) || 1.2;
$("speed").value = speed;
$("speed").addEventListener("input", () => {
  speed = Number($("speed").value);
  localStorage.setItem("speed", speed);
});

const pad = $("pad");
pad.addEventListener("pointerdown", (e) => {
  pad.setPointerCapture(e.pointerId);
  if (!fingers.size) gesture = { at: e.timeStamp, far: 0, most: 0, drag: e.timeStamp - lastTap < TAP };
  fingers.set(e.pointerId, { x: e.clientX, y: e.clientY, at: e.timeStamp });
  gesture.most = Math.max(gesture.most, fingers.size);
  pad.classList.add("on");
});

pad.addEventListener("pointermove", (e) => {
  const f = fingers.get(e.pointerId);
  if (!f) return;
  const [dx, dy, dt] = [e.clientX - f.x, e.clientY - f.y, Math.max(1, e.timeStamp - f.at)];
  Object.assign(f, { x: e.clientX, y: e.clientY, at: e.timeStamp });
  gesture.far += Math.hypot(dx, dy);
  if (gesture.far < SLOP) return;
  if (gesture.most === 1) {
    if (gesture.drag) press("Left", true);
    // Slow is precise, fast crosses the screen.
    const gain = speed * (0.8 + Math.min(Math.hypot(dx, dy) / dt, 3));
    push({ move: [dx * gain, dy * gain] });
  } else if (gesture.most === 2) {
    rest = [rest[0] + dx / 2, rest[1] + dy / 2];
    const whole = rest.map(Math.trunc);
    rest = rest.map((r, i) => r - whole[i]);
    if (whole[0] || whole[1]) push({ scroll: whole });
  }
});

for (const type of ["pointerup", "pointercancel"]) {
  pad.addEventListener(type, (e) => {
    if (!fingers.delete(e.pointerId) || fingers.size) return;
    pad.classList.remove("on");
    press("Left", false);
    const tapped = type === "pointerup" && gesture.far < SLOP && e.timeStamp - gesture.at < TAP;
    const button = tapped && [, "Left", "Right"][gesture.most];
    if (!button) return;
    press(button, true);
    press(button, false);
    if (button === "Left") lastTap = e.timeStamp;
  });
}

for (const b of document.querySelectorAll("[data-button]")) {
  const button = b.dataset.button;
  b.addEventListener("pointerdown", (e) => {
    b.setPointerCapture(e.pointerId);
    press(button, true);
  });
  b.addEventListener("pointerup", () => press(button, false));
  b.addEventListener("pointercancel", () => press(button, false));
  // From a keyboard or a screen reader there is only a click.
  b.addEventListener("click", (e) => {
    if (e.detail) return;
    press(button, true);
    press(button, false);
  });
}

// ---- Keyboard

// Tapping a key must not close the screen keyboard.
$("touch").addEventListener("mousedown", (e) => e.target !== $("type") && e.preventDefault());

const held = () => [...document.querySelectorAll('[data-mod][aria-pressed="true"]')].map((b) => Number(b.dataset.mod));
function letGo() {
  for (const b of document.querySelectorAll("[data-mod]")) b.setAttribute("aria-pressed", false);
}

for (const b of document.querySelectorAll("[data-mod]")) {
  b.addEventListener("click", () => b.setAttribute("aria-pressed", b.getAttribute("aria-pressed") !== "true"));
}
function key(code) {
  push({ keys: [...held(), code] });
  letGo();
}
for (const b of document.querySelectorAll("[data-key]")) b.addEventListener("click", () => key(Number(b.dataset.key)));

// Screen keyboards report no keys, only that the text changed. So compare it with what it was. The
// invisible character in front makes Backspace do something when nothing is left.
const FRONT = "​";
const type = $("type");
let typed = [];

function blank() {
  type.value = FRONT;
  typed = [FRONT];
}

type.addEventListener("focus", () => {
  blank();
  document.body.classList.add("typing");
});
type.addEventListener("blur", () => {
  type.value = "";
  document.body.classList.remove("typing");
});
type.addEventListener("input", () => {
  const now = Array.from(type.value);
  let same = 0;
  while (same < typed.length && typed[same] === now[same]) same++;
  const added = now.slice(same).filter((c) => c !== FRONT).join("");
  if (added && held().length) {
    for (const c of added) push({ combo: [held(), c.toLowerCase()] });
    letGo();
    type.value = typed.join("");
    return;
  }
  // The character in front only counts when it was alone.
  const removed = typed.length - same - (same === 0 && typed.length > 1 ? 1 : 0);
  for (let i = 0; i < removed; i++) push({ keys: [BACKSPACE] });
  if (added) push({ text: added });
  if (now[0] !== FRONT) type.value = FRONT + added;
  typed = Array.from(type.value);
});
$("type-form").addEventListener("submit", (e) => {
  e.preventDefault();
  key(ENTER);
  blank();
});

// iPhones lay the screen keyboard over the page instead of making it smaller.
window.visualViewport?.addEventListener("resize", () => {
  document.body.style.height = `${window.visualViewport.height}px`;
  window.scrollTo(0, 0);
});

// ---- Start

const code = location.hash.slice(1);
history.replaceState(null, "", "/"); // the code works once, so a reload must not try it again
fetch(`/state?rev=0`).then(
  (reply) => {
    if (reply.ok) return follow();
    showPairing();
    if (code) pair(code);
  },
  () => follow(),
);
