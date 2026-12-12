/** Display preferences are local to this app. A locked-down webview can
 * still change its appearance for the lifetime of the window. */
export function readPreference(key: string) {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

export function savePreference(key: string, value: string | null) {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, value);
  } catch {
    // The component keeps the preference in memory.
  }
}
