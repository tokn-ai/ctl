import { defineExtension } from "../api";
import manifest from "./extension.json";
import { htopCpu } from "./signals";

export default defineExtension({
  ...manifest,
  screen: { region: "header", interval_ms: 1000 },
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
