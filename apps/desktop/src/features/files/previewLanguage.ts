// Use the link's filename, since the resolved symlink target may have no extension.
export function previewLanguage(filename: string): string {
  const name = filename.toLowerCase();
  if (/\.(md|markdown|mdown|mkd|mkdn|mdwn)$/.test(name)) return "markdown";
  if (/^(gnu)?makefile$/.test(name)) return "makefile";
  return /\.([^.]+)$/.exec(name)?.[1] ?? "";
}
