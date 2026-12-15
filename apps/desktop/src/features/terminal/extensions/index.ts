import type { ActivityExtension } from "./api";
import cargo from "./cargo";
import codex from "./codex";
import htop from "./htop";

/** Only trusted modules bundled with Desktop can register activity hooks. */
export const extensions: readonly ActivityExtension[] = [cargo, codex, htop];
