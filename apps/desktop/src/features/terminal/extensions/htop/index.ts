import { defineExtension } from "../api";
import manifest from "./extension.json";
import { htopCpu } from "./signals";

export default defineExtension({
  ...manifest,
  create(ctx) {
    ctx.setUnreadPolicy("silent");
    return {
      onScreenChange(lines) {
        const usage = htopCpu(lines);
        if (usage === null) ctx.clear();
        else ctx.setMetric("CPU", usage);
      },
    };
  },
});
