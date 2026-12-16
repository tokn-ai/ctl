import { useLayoutEffect, useMemo } from "react";
import { setAttachmentDeliveryMode } from "../../lib/tauri";
import type { ActivityRegion, AttachmentDeliveryMode, AttachmentDeliveryRequest } from "../../lib/types";
import { LatestTaskQueue } from "./LatestTaskQueue";

/** Each new attachment streams by default. Serialize requests per channel so
 * a slow background switch cannot land after a newer foreground switch. */
export function useAttachmentDelivery(attachment_id: string | null, mode: AttachmentDeliveryMode, region?: ActivityRegion) {
  const delivery = useMemo(() => {
    const queue = new LatestTaskQueue();
    let desired: Pick<AttachmentDeliveryRequest, "mode" | "activity_region"> | null = { mode: "stream" };
    function request(mode: AttachmentDeliveryMode, region?: ActivityRegion) {
      const activity_region = mode === "state" ? region : undefined;
      if (!attachment_id || (desired?.mode === mode && desired.activity_region === activity_region)) return;
      const next = { attachment_id, mode, ...(activity_region && { activity_region }) };
      desired = next;
      void queue.submit(() => setAttachmentDeliveryMode(next), () => {
        // A closing channel may reject an optional hint. Let later input or
        // visibility changes retry without failing the terminal connection.
        if (desired === next) desired = null;
      });
    }
    return { request, cancel: () => queue.cancelPending() };
  }, [attachment_id]);
  useLayoutEffect(() => delivery.cancel, [delivery]);
  useLayoutEffect(() => { delivery.request(mode, region); }, [delivery, mode, region]);
  return delivery.request;
}
