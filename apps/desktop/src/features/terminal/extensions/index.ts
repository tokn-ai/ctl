import type { ActivityManifest } from "./api";
import cargo from "./cargo/extension.json";
import codex from "./codex/extension.json";
import htop from "./htop/extension.json";

// Read only data on the UI thread. No extension module is evaluated here.
function manifest(value: Omit<ActivityManifest, "screen"> & {
  screen?: { region: string; interval_ms: number; changes_only?: boolean };
}): ActivityManifest {
  const { screen, ...metadata } = value;
  if (!screen) return metadata;
  const { region, interval_ms } = screen;
  if (region !== "header" && region !== "cursor" && region !== "footer") return metadata;
  return { ...metadata, screen: { ...screen, region, interval_ms: Math.max(100, interval_ms) } };
}

export const extensions = [manifest(cargo), manifest(codex), manifest(htop)];
