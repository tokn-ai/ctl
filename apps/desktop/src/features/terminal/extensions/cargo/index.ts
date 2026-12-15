import { defineExtension } from "../api";
import manifest from "./extension.json";
import { cargoProgress, oscProgress } from "./signals";

type Progress = NonNullable<ReturnType<typeof oscProgress>>;

export default defineExtension<{ progress: Progress }>({
  ...manifest,
  osc: [9],
  screen: { region: "cursor", interval_ms: 150 },
  onOsc(hints, _code, payload) {
    const progress = oscProgress(payload);
    if (progress !== null) hints.progress = progress;
  },
  create(ctx) {
    ctx.setUnreadPolicy("completion");
    let native_progress = false;

    function report(progress: Progress) {
      if (progress === "done") {
        if (ctx.activity?.kind === "progress") ctx.complete();
      } else {
        ctx.setProgress(progress === "indeterminate" ? null : progress / 100);
      }
    }

    return {
      onOutput(hints) {
        if (hints?.progress !== undefined) {
          native_progress = true;
          report(hints.progress);
        }
        // Old build lines can remain visible after OSC 9 has cleared the ring.
        if (native_progress) return "skip";
      },
      onScreenChange(lines) {
        const progress = cargoProgress(lines);
        if (progress !== null) report(progress);
      },
    };
  },
});
