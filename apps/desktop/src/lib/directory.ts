/** Backslashes in POSIX folder names are literal characters. */
export function isWindowsDirectory(directory: string) {
  return /^(?:[a-z]:[\\/]|\\|~\\)/i.test(directory);
}

/** Keep separators with the folder they introduce, and a trailing separator with the leaf. */
export function directoryParts(directory: string, label = directory) {
  const separators = isWindowsDirectory(directory) ? /[\\/]+/g : /\/+/g;
  const parts: string[] = [];
  let start = 0;
  for (const match of label.matchAll(separators)) {
    const index = match.index;
    if (index === 0 || index + match[0].length === label.length) continue;
    parts.push(label.slice(start, index));
    start = index;
  }
  parts.push(label.slice(start));
  return parts;
}
