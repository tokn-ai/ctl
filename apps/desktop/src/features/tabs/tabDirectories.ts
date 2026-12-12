import { isWindowsDirectory } from "../../lib/directory";

interface FolderBranch {
  /** Null when more than one distinct directory shares this suffix. */
  directory: string | null;
  children: Map<string, FolderBranch>;
}

interface TabDirectory {
  host_key: string;
  directory: string | null;
}

/** Keep the shortest distinguishing directory suffix on each host. */
export function tabDirectoryLabels(tabs: readonly TabDirectory[]): (string | null)[] {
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
    const suffixes: { branch: FolderBranch; start: number }[] = [];
    const parts = Array.from(path.matchAll(windows ? /[^\\/]+/g : /[^/]+/g));
    for (const part of parts.reverse()) {
      let branch: FolderBranch | undefined = children.get(part[0]);
      if (!branch) {
        branch = { directory: path, children: new Map() };
        children.set(part[0], branch);
      } else if (branch.directory !== path) {
        branch.directory = null;
      }
      suffixes.push({ branch, start: part.index });
      children = branch.children;
    }
    return { path, suffixes };
  });

  return folders.map((folder) => {
    if (!folder) return null;
    const unique = folder.suffixes.find(({ branch }) => branch.directory !== null);
    return folder.path.slice(unique?.start ?? 0);
  });
}
