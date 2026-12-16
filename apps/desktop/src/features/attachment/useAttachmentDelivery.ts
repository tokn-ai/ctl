import { useLayoutEffect, useMemo } from "react";
import { setAttachmentDeliveryMode } from "../../lib/tauri";
import type { AttachmentDeliveryMode } from "../../lib/types";
import { LatestTaskQueue } from "./LatestTaskQueue";

/** Each new attachment streams by default. Serialize requests per channel so
 * a slow background switch cannot land after a newer foreground switch. */
export function useAttachmentDelivery(attachment_id: string | null, mode: AttachmentDeliveryMode) {
  const delivery = useMemo(() => {
    const queue = new LatestTaskQueue();
    let desired: AttachmentDeliveryMode | null = "stream";
    function request(next: AttachmentDeliveryMode) {
      if (!attachment_id || desired === next) return;
      desired = next;
      void queue.submit(() => setAttachmentDeliveryMode({ attachment_id, mode: next }), () => {
        // A closing channel may reject an optional hint. Let later input or
        // visibility changes retry without failing the terminal connection.
        if (desired === next) desired = null;
      });
    }
    return { request, cancel: () => queue.cancelPending() };
  }, [attachment_id]);
  useLayoutEffect(() => delivery.cancel, [delivery]);
  useLayoutEffect(() => { delivery.request(mode); }, [delivery, mode]);
  return delivery.request;
}
