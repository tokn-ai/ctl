import { isWindowsDirectory } from "../../lib/directory";
import { sharedPrefixes } from "./sharedPrefixes";

interface FolderBranch {
  /** Null when more than one distinct directory shares this suffix. */
  directory: string | null;
  children: Map<string, FolderBranch>;
  shared_start: number;
  shared_end: number;
}

interface TabDirectory {
  host_key: string;
  directory: string | null;
}

export interface TabDirectoryLabel {
  suffix: string;
  keep_start: boolean;
}

function compareEdges(siblings: Map<string, FolderBranch>) {
  if (siblings.size < 2) return;
  const names = [...siblings.keys()];
  const reversed = names.map((name) => Array.from(name).reverse().join(""));
  const starts = sharedPrefixes(names);
  const ends = sharedPrefixes(reversed);
  names.forEach((name, index) => {
    const branch = siblings.get(name)!;
    branch.shared_start = starts.get(name)!;
    branch.shared_end = ends.get(reversed[index])!;
  });
}

/** Keep the shortest distinguishing directory suffix on each host. */
export function tabDirectoryLabels(tabs: readonly TabDirectory[]): (TabDirectoryLabel | null)[] {
  const hosts = new Map<string, Map<string, FolderBranch>>();
  const folders = tabs.map(({ host_key, directory }) => {
    if (!directory) return null;
    const windows = isWindowsDirectory(directory);
    const path = directory.replace(windows ? /[\\/]+$/ : /\/+$/, "");
    if (!path || (windows && /^[a-z]:$/i.test(path))) return { path: directory, suffixes: [] };

    // Index components from the leaf up. Multiple tabs in the same folder
    // share their label and never force each other to show a longer path.
    let children = hosts.get(host_key);
    if (!children) {
      children = new Map<string, FolderBranch>();
      hosts.set(host_key, children);
    }
    const suffixes: { branch: FolderBranch; siblings: Map<string, FolderBranch>; start: number }[] = [];
    const parts = Array.from(path.matchAll(windows ? /[^\\/]+/g : /[^/]+/g));
    for (const part of parts.reverse()) {
      let branch: FolderBranch | undefined = children.get(part[0]);
      if (!branch) {
        branch = { directory: path, children: new Map(), shared_start: 0, shared_end: 0 };
        children.set(part[0], branch);
      } else if (branch.directory !== path) {
        branch.directory = null;
      }
      suffixes.push({ branch, siblings: children, start: part.index });
      children = branch.children;
    }
    return { path, suffixes };
  });

  const compared = new Set<Map<string, FolderBranch>>();
  return folders.map((folder) => {
    if (!folder) return null;
    const unique = folder.suffixes.find(({ branch }) => branch.directory !== null);
    if (!unique) return { suffix: folder.path, keep_start: true };
    if (!compared.has(unique.siblings)) {
      compareEdges(unique.siblings);
      compared.add(unique.siblings);
    }
    return {
      suffix: folder.path.slice(unique.start),
      keep_start: unique.branch.shared_start < unique.branch.shared_end,
    };
  });
}
