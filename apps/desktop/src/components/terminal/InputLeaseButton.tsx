import { useEffect, useState } from "react";
import { inputRequestDescription } from "../../features/attachment/attachmentFeedback";
import { useLocale } from "../../features/i18n/LocaleContext";
import type { DisplayText } from "../../features/i18n/messages";
import type { AttachmentViewState, InputControl, InputDecision } from "../../lib/types";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { Icon } from "../ui/Icon";
import { guardButtonPress } from "../ui/keyRelease";

type LeaseRequest = AttachmentViewState["input_lease_request"];
type Pending = NonNullable<InputControl["pending"]>;

export function inputActionTitle(owned: boolean | undefined, request: LeaseRequest, control?: InputControl) {
  if (request?.status === "pending") return request.acquire ? "pane.input_request" : "pane.release_request";
  if (control?.pending?.by_client) return "pane.input_cancel";
  if (control?.pending && owned) return "pane.input_keep";
  if (control?.borrowed?.lent_by_client) return "pane.input_reclaim";
  if (request?.status === "denied") return "pane.input_in_use_request";
  return owned ? "pane.release_input" : "pane.take_input";
}

function Countdown({ pending }: { pending: Pending }) {
  const { t, formatText } = useLocale();
  const [seconds, setSeconds] = useState(() => Math.ceil((pending.deadline_ms === undefined
    ? pending.remaining_ms : Math.max(0, pending.deadline_ms - performance.now())) / 1000));
  useEffect(() => {
    const deadline = pending.deadline_ms ?? performance.now() + pending.remaining_ms;
    let timer: ReturnType<typeof setTimeout>;
    function tick() {
      const left = Math.max(0, deadline - performance.now());
      setSeconds(Math.ceil(left / 1000));
      if (left > 0) timer = setTimeout(tick, left % 1000 || 1000);
    }
    tick();
    return () => clearTimeout(timer);
  }, [pending.deadline_ms, pending.remaining_ms]);
  const description = formatText(inputRequestDescription(pending));
  return <span className="pane-input-countdown" role="status" title={description}>
    <span>{description}</span>
    <strong>{seconds ? t("pane.input_countdown", { seconds }) : t("pane.input_request")}</strong>
  </span>;
}

const outcomes = {
  busy: "pane.input_busy",
  unavailable: "pane.input_unavailable",
  declined: "pane.input_declined",
  owner_active: "pane.input_owner_active",
  stale: "pane.input_stale",
  reclaimed: "pane.input_reclaimed",
  timed_out: "pane.input_timed_out",
  cancelled: null,
};

export function InputLeaseButton({ live, owned = false, request, control, feedback, on_toggle }: {
  live: boolean;
  owned?: boolean;
  request?: LeaseRequest;
  control?: InputControl;
  feedback?: DisplayText | null;
  on_toggle?(decision?: InputDecision): void;
}) {
  const { t, formatText } = useLocale();
  const sending = live && request?.status === "pending";
  const denied = live && request?.status === "denied";
  const label = t(inputActionTitle(owned, live ? request : undefined, live ? control : undefined));
  const pending = live && !sending && control?.pending;
  if (pending && (owned || pending.by_client)) {
    return <>
      <Countdown key={pending.request_id} pending={pending} />
      <button className="pane-input" disabled={!on_toggle} onKeyDown={guardButtonPress}
        onClick={() => on_toggle?.(owned ? "decline" : "cancel")}>{label}</button>
      {owned && <button className="pane-input" disabled={!on_toggle} onKeyDown={guardButtonPress}
        onClick={() => on_toggle?.("allow")}>{t("pane.input_allow")}</button>}
    </>;
  }
  const reclaim = live && control?.borrowed?.lent_by_client;
  const outcome = control?.outcome && outcomes[control.outcome];
  const notice = feedback ? formatText(feedback) : outcome && t(outcome);
  return <><button className="pane-input" data-read-only={(live && !owned) || undefined}
    disabled={!live || sending || !on_toggle} aria-busy={sending} onClick={() => on_toggle?.()} onKeyDown={guardButtonPress}
    aria-label={label}
    title={sending || reclaim ? label : denied ? t("pane.input_occupied_hint") : owned ? t("pane.input_enabled_hint") : t("pane.read_only_hint")}>
    <Icon name="keyboard" />{sending || reclaim ? label : denied ? t("pane.input_in_use") : !owned && t("pane.read_only")}
  </button>{live && !sending && notice ? <InlineFeedback severity="warning">{notice}</InlineFeedback> : null}</>;
}
