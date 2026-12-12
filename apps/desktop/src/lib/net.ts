// Shapes of what src-tauri/src/net.rs returns.
export type Kind = "mac" | "windows" | "linux" | "android";
export type Me = { name: string; kind: Kind; fingerprint: string; version: number; addr: string | null };
export type Side = "left" | "right" | "above" | "below";
export type Peer = {
  name: string;
  kind: Kind;
  fingerprint: string;
  addr: string;
  rtt: number | null;
  clipboard: boolean;
  /** Where it sits, to share the mouse and keyboard, and whether it can take them now. */
  input: { side: Side | null; ready: boolean } | null;
};
export type Nearby = { name: string; kind: Kind; fingerprint: string; addr: string; version: number };
/** All files going one way between this device and a peer. */
export type Transfer = {
  peer: string;
  incoming: boolean;
  files: number;
  failed: number;
  error: string | null; // the last failure
  running: boolean;
  percent: number | null; // null when the number of files still to come is unknown
};
export type NetEvent = { type: string; fingerprint?: string; theirs?: number };

export const KIND: Record<Kind, string> = { mac: "macOS", windows: "Windows", linux: "Linux", android: "Android" };

const files = (n: number) => (n === 1 ? "1 file" : `${n} files`);

export function transferText(t: Transfer) {
  if (t.running) {
    return `${t.incoming ? "Receiving" : "Sending"} ${files(t.files)}${t.percent == null ? "" : ` · ${t.percent}%`}`;
  }
  const done = t.incoming ? "received" : "sent";
  return t.failed ? `${t.failed} of ${files(t.files)} not ${done}` : `${files(t.files)} ${done}`;
}

export const ms = (rtt: number) => `${rtt < 1 ? "<1" : Math.round(rtt)} ms`;

/** Which side has to update when two devices speak different protocol versions. */
export const updateNote = (name: string, theirs: number, ours: number) =>
  theirs > ours ? `Update mDesk on this device to link with ${name}.` : `Update mDesk on ${name} to link with it.`;
