/** The codec string of an H.264 key picture ("avc1.42c029"), read from its SPS: a decoder wants to
    know the profile and level before it starts. */
export function h264(data: Uint8Array): string {
  for (let i = 0; i + 6 < data.length; i++) {
    if (data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1 && (data[i + 3] & 31) === 7) {
      const hex = (n: number) => n.toString(16).padStart(2, "0");
      return `avc1.${hex(data[i + 4])}${hex(data[i + 5])}${hex(data[i + 6])}`;
    }
  }
  return "avc1.42c029";
}
