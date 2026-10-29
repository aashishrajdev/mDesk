// Shapes of what src-tauri/src/net.rs returns.
export type Kind = "mac" | "windows" | "linux" | "android";
export type Me = { name: string; kind: Kind; fingerprint: string; version: number; addr: string | null };
export type Peer = { name: string; kind: Kind; fingerprint: string; addr: string; rtt: number | null };
export type Nearby = { name: string; kind: Kind; fingerprint: string; addr: string; version: number };
export type NetEvent = { type: string; fingerprint?: string; theirs?: number };

export const KIND: Record<Kind, string> = { mac: "macOS", windows: "Windows", linux: "Linux", android: "Android" };

export const ms = (rtt: number) => `${rtt < 1 ? "<1" : Math.round(rtt)} ms`;

/** Which side has to update when two devices speak different protocol versions. */
export const updateNote = (name: string, theirs: number, ours: number) =>
  theirs > ours ? `Update mDesk on this device to link with ${name}.` : `Update mDesk on ${name} to link with it.`;
