import { useCallback, useRef, useState } from "react";

/** A menu and a native shortcut can both run before React publishes busy state. */
export function usePendingTabCloses() {
  const owners = useRef(new Map<string, symbol>());
  const [closingTabKeys, setKeys] = useState<ReadonlySet<string>>(() => new Set());
  const isClosingTab = useCallback((key: string) => owners.current.has(key), []);
  const hasPendingTabCloses = useCallback(() => owners.current.size > 0, []);

  const reserveTabs = useCallback((keys: readonly string[]) => {
    if (!keys.length || keys.some(isClosingTab)) return null;
    const token = Symbol();
    for (const key of keys) owners.current.set(key, token);
    setKeys(new Set(owners.current.keys()));
    // A daemon restart may release a key and a new close may then claim it.
    const owns = (key: string) => owners.current.get(key) === token;
    return {
      owns,
      release() {
        for (const key of keys) if (owns(key)) owners.current.delete(key);
        setKeys(new Set(owners.current.keys()));
      },
    };
  }, [isClosingTab]);

  const cancelTabCloses = useCallback((matches: (key: string) => boolean) => {
    for (const key of owners.current.keys()) if (matches(key)) owners.current.delete(key);
    setKeys(new Set(owners.current.keys()));
  }, []);
  return { closingTabKeys, isClosingTab, hasPendingTabCloses, reserveTabs, cancelTabCloses };
}
