import { useEffect, useMemo, useRef } from "react";
import type { AttachmentActions } from "../attachment/useAttachment";
import type { TerminalLocation } from "../terminal/terminalLocation";
import { useNotificationEnvironment } from "./NotificationContext";

/** Report from the attachment owner so hidden panes and teardown share one lifecycle. */
export function useAttachmentNotifications(
  attachment: Pick<AttachmentActions, "state" | "reconnect" | "connection_attempt">,
  location?: TerminalLocation,
) {
  const registry = useNotificationEnvironment()?.attachments;
  const lifetime = useMemo(() => ({ owner: null as string | null, mounted: false }), [registry]);
  const latest = useRef(attachment);
  latest.current = attachment;
  const { state, connection_attempt } = attachment;
  const session_key = location?.session_key;
  const terminal_id = location?.terminal_id;
  useEffect(() => {
    if (!registry) return;
    lifetime.owner ??= registry.createOwner();
    lifetime.mounted = true;
    return () => {
      lifetime.mounted = false;
      // React StrictMode replays effects without starting a new connection.
      queueMicrotask(() => {
        if (!lifetime.mounted && lifetime.owner) {
          registry.remove(lifetime.owner);
          lifetime.owner = null;
        }
      });
    };
  }, [registry, lifetime]);
  useEffect(() => {
    if (!lifetime.owner || !registry) return;
    const scope = session_key === undefined ? undefined : { session_key, terminal_id: terminal_id ?? null };
    registry.report(lifetime.owner, state, () => latest.current.reconnect(), connection_attempt, scope);
  }, [connection_attempt, lifetime, registry, session_key, state, terminal_id]);
}
