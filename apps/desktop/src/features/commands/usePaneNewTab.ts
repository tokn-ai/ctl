import { useSyncExternalStore } from "react";
import { useCommandEnvironment } from "./CommandContext";
import { COMMAND_IDS } from "./commandIds";
import type { CommandArguments } from "./types";

const noCommands = () => () => {};

/** Focus and the command's folder can arrive in separate renders. */
export function usePaneNewTab(pane: CommandArguments["pane"]) {
  const environment = useCommandEnvironment();
  const dispatcher = pane && environment?.dispatcher;
  const directory = useSyncExternalStore(dispatcher?.subscribe ?? noCommands,
    () => dispatcher?.enabledCommand(COMMAND_IDS.newTab, { pane })?.detail);
  if (!directory || !dispatcher) return null;
  return { directory, run: () => { dispatcher.execute(COMMAND_IDS.newTab, { pane }); } };
}
