/** A label's longest shared prefix occurs with a neighbor in sorted order.
 * Repeated tabs for the same label must not mask a different neighbor. */
export function sharedPrefixes(labels: Iterable<string>): Map<string, number> {
  const names = [...new Set(labels)].sort();
  const lengths = new Map<string, number>();
  let previous = 0;
  for (let i = 0; i < names.length; i++) {
    const name = names[i];
    const next = names[i + 1];
    let shared = 0;
    while (next && shared < name.length && name[shared] === next[shared]) shared++;
    lengths.set(name, Math.max(previous, shared));
    previous = shared;
  }
  return lengths;
}

let graphemes: Intl.Segmenter | undefined;

/** Keep the first different character whole, even for emoji or combining marks. */
export function labelOffsets(labels: Iterable<string>) {
  const offsets = sharedPrefixes(labels);
  for (const [label, offset] of offsets) {
    if (!offset || offset === label.length) continue;
    let start = offset;
    if (/[^\x00-\x7f]/.test(label)) {
      graphemes ??= new Intl.Segmenter();
      start = graphemes.segment(label).containing(offset)!.index;
    }
    // Trailing whitespace in a right-to-left box can appear at its left edge.
    while (start && /\s/.test(label[start - 1])) start--;
    offsets.set(label, start);
  }
  return offsets;
}
