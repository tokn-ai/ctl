import { isWindowsDirectory } from "../../lib/directory";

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

interface TabDirectoryLabel {
  suffix: string;
  keep_start: boolean;
}

// The longest common prefix of a name and any sibling occurs between
// neighbors in sorted order. Reverse the names to compare their ends too.
function compareEdges(siblings: Map<string, FolderBranch>) {
  if (siblings.size < 2) return;
  const entries = Array.from(siblings, ([name, branch]) => ({ name, branch }));
  for (const edge of ["shared_start", "shared_end"] as const) {
    if (edge === "shared_end") {
      for (const entry of entries) entry.name = Array.from(entry.name).reverse().join("");
    }
    entries.sort((a, b) => a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
    for (let i = 1; i < entries.length; i++) {
      const left = entries[i - 1];
      const right = entries[i];
      let shared = 0;
      while (shared < left.name.length && left.name[shared] === right.name[shared]) shared++;
      left.branch[edge] = Math.max(left.branch[edge], shared);
      right.branch[edge] = Math.max(right.branch[edge], shared);
    }
  }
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
