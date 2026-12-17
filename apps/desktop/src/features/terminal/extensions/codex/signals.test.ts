import { describe, expect, it } from "vitest";
import { codexActivity, codexProgramStatus } from "./signals";

describe("Codex OSC 7501", () => {
  it.each(["idle", "working", "done", "error"])("recognizes the root %s state", (state) => {
    expect(codexProgramStatus(`state=${state}:app=codex`)).toBe(state);
  });

  it.each([
    ["question", "question"], ["auth", "other"], ["permission", "approval"], ["future", "other"],
  ])("recognizes a %s blocking the active turn", (kind, reason) => {
    expect(codexProgramStatus(`state=blocked:app=codex:kind=${kind}`)).toBe(reason);
  });

  it.each([
    ["startup/trust", "permission", "approval"],
    ["startup/hooks", "permission", "approval"],
    ["startup/update", "question", "question"],
  ])("keeps %s independent from the current turn", (id, kind, status) => {
    expect(codexProgramStatus(`state=blocked:app=codex:kind=${kind}:id=${id}`)).toEqual({ id, status });
    expect(codexProgramStatus(`state=clear:id=${id}`)).toEqual({ id, status: "clear" });
  });

  it("accepts reordered fields and a root clear", () => {
    expect(codexProgramStatus("app=codex:other=value:state=working")).toBe("working");
    expect(codexProgramStatus("app=codex:state=blocked")).toBe("other");
    expect(codexProgramStatus("kind=permission:app=codex:state=blocked")).toBe("approval");
    expect(codexProgramStatus("state=clear")).toBe("clear");
    expect(codexProgramStatus("state=clear:app=codex")).toBe("clear");
  });

  it.each([
    "state=blocked:app=codex:kind=permission:id=startup/unknown", "state=clear:id=startup/unknown",
    "state=blocked:id=startup/trust", "state=working:app=codex:id=startup/trust",
    "state=clear:id=startup/trust:app=other", "state=clear:id=startup/trust:id=startup/update",
    "state=clear:id=", "state=blocked:app=codex:kind=permission:kind=question", "state=clear:malformed",
    "state=done", "state=done:app=some-codex", "state=busy:app=codex", "state=clear:app=other",
    "state=done:app=codex:state=working", "state=working:app=other:app=codex",
    "state=working:app=codex:detail=" + "x".repeat(512),
  ])("ignores unrelated, ambiguous or oversized records (%#)", (data) => {
    expect(codexProgramStatus(data)).toBeNull();
  });
});

describe("Codex fallback activity", () => {
  const composer = "› Ask Codex to do anything";
  const active = "• Designing session recording (16m 34s • esc to interrupt) · 1 background terminal running";
  const detect = (lines: string[], title: string | null = null, notification = false) =>
    codexActivity({ title, lines, notification });

  it.each([
    "Working (1s • esc to interrupt)", active, "• Building examples (1h 00m 00s • f12 to interrupt)",
  ])("prioritizes a queued question over a running turn (%#)", (status) => {
    expect(detect([status, "", "Queued follow-up inputs", "1 question", "shift+tab to answer", composer])).toBe("question");
  });

  it.each([null, "[ ! ] Action Required", "[ . ] Action Required | project", "⠴ project", "Working"])(
    "keeps a question above the composer visible through title changes (%#)", (title) => {
      const queue = ["• Queued follow-up inputs", "  ? 1 question", "    shift+← to answer"];
      expect(detect(queue, title)).toBe("question");
      expect(detect([active, ...queue, "", composer, "? for shortcuts"], title)).toBe("question");
    },
  );

  it.each([
    ["? 2 questions · 15s", "⇧← to answer"],
    ["? 1 question", "alt+↑ to answer"],
    ["? 2 questions", "ctrl+e to answer"],
    ["? 1 question   shift+← to answer"],
    ["• Queued follow-up inputs", "↳ a draft", "? 1 question"],
  ])("recognizes queue variants when work continues (%#)", (...queue) => {
    expect(detect([active, ...queue, composer])).toBe("question");
  });

  it("ignores queued drafts, transcript examples and an answered question", () => {
    expect(detect([active, "• Queued follow-up inputs", "↳ draft", "⇧← edit last queued message", composer])).toBe("working");
    expect(detect(["I have 1 question", composer, "? for shortcuts"])).toBe("idle");
    expect(detect(["• Queued follow-up inputs", "? 1 question", "shift+← to answer", "Answered.", active, composer])).toBe("working");
    expect(detect([active, "? 0 questions", "shift+← to answer", composer])).toBe("working");
  });

  it("recognizes a spinner before a full status row has been painted", () => {
    expect(detect([composer, "? for shortcuts"], "⠏ project")).toBe("working");
    expect(detect([], "● ⠹ project")).toBe("working");
    expect(detect([], "Working")).toBe("working");
  });

  it("recognizes a timer-only working status near the composer, without matching arbitrary durations", () => {
    expect(detect(["• Working (10s)", composer, "? for shortcuts"])).toBe("working");
    expect(detect(["Working (1h 02m 33s)", composer, "? for shortcuts"])).toBe("working");
    expect(detect(["• Ran tests (10s)", composer, "? for shortcuts"])).toBe("idle");
    expect(detect(["• Working (10s)", "Done", composer, "? for shortcuts"])).toBe("idle");
    expect(detect(["I saw Working (10s)", composer, "? for shortcuts"])).toBe("idle");
  });

  it("recognizes both blinking action titles even with a stale busy row", () => {
    expect(detect([], "Action Required")).toBe("other");
    expect(detect([active], "[ ! ] Action Required | project")).toBe("other");
    expect(detect([active], "[ . ] Action Required | project")).toBe("other");
    expect(detect([], "Action Required in documentation")).toBe("unknown");
  });

  it.each([
    "enter to submit answer · esc to interrupt", "Enter to submit all", "shift+tab to answer",
    "tab or esc to clear notes · enter to submit answer",
  ])("recognizes the active question footer (%#)", (prompt) => {
    expect(detect([prompt], null, true)).toBe("question");
    expect(detect([active, prompt])).toBe("question");
  });

  it("uses a visible question menu to distinguish a question from a generic dialog", () => {
    expect(detect(["Question 1/2", "› 1. First choice", "2. Second choice"])).toBe("question");
    expect(detect([active, "Question 1/2", "› 1. First choice"], "⠴ project")).toBe("question");
    expect(detect(["Question 1 of 2", "› 1. Yes"], "[ ! ] Action Required")).toBe("question");
    expect(detect(["Enter to confirm or esc to cancel"])).toBe("other");
  });

  it("identifies approval choices when a long command hides the heading", () => {
    const options = ["› 1. Yes, proceed (y)", "  2. Yes, and don’t ask again for commands that start with"];
    expect(detect(["Would you like to run the following command?", ...Array(20).fill("command"), ...options])).toBe("approval");
    expect(detect(options, "[ ! ] Action Required | project")).toBe("approval");
    expect(detect(["1. Yes, proceed (y)", "› 2. Yes, and don't ask again for these files"])).toBe("approval");
    expect(detect(["› 3. No, and tell Codex what to do differently"])).toBe("approval");
  });

  it.each([
    "Would you like to run the following command?", "Would you like to make the following edits?",
    "Would you like to grant these permissions?", "Would you like to send input to the existing terminal?",
  ])("recognizes an approval heading with confirmation controls (%#)", (prompt) => {
    expect(detect([prompt, "Press enter to confirm or esc to cancel"])).toBe("approval");
    expect(detect([prompt])).toBe("unknown");
  });

  it("ignores answered approvals, examples, and hints in previous messages", () => {
    const previous = ["Would you like to run the following command?", "› 1. Yes, proceed (y)", "Enter to confirm"];
    expect(detect([...previous, composer, "85% context left"])).toBe("idle");
    expect(detect(["Question 1/2", "enter to submit all", composer, "? for shortcuts"])).toBe("idle");
    expect(detect(["The prompt says enter to confirm or esc to cancel"])).toBe("unknown");
    expect(detect(["Use shift+tab to answer", "Question 1/2"])).toBe("unknown");
    expect(detect(["1. Yes, proceed (y)", "2. Yes, and don’t ask again"])).toBe("unknown");
    expect(detect(["› 1. Yes"])).toBe("unknown");
  });

  it("recognizes explicit idle and notifications", () => {
    expect(detect([], "Idle")).toBe("idle");
    expect(detect([], "Ready | project")).toBe("idle");
    expect(detect(["  Ready · project"])).toBe("idle");
    expect(detect(["■ Conversation interrupted — tell the model what to do differently."])).toBe("idle");
    expect(detect([], null, true)).toBe("idle");
    expect(detect([composer, "  ? for shortcuts"])).toBe("idle");
    expect(detect([composer], "project")).toBe("idle");
  });

  it.each([
    "  GPT-6.3-Astra · project · weekly 93% left", "gpt-5.x", "gpt-5.1-codex-max high · project",
    "GPT-6.3-Astra persistent · project",
    " 85% context left", "project · 100% context left · branch",
  ])("pairs a composer with its status row without overriding active work (%#)", (footer) => {
    expect(detect([composer, "", footer])).toBe("idle");
    expect(detect([active, composer, "", footer])).toBe("working");
    expect(detect([footer])).toBe("unknown");
    expect(detect([footer, composer])).toBe("unknown");
  });

  it("does not infer completion from silence, output, a free-standing title or a composer alone", () => {
    expect(detect([])).toBe("unknown");
    expect(detect(["Building an answer", "The word Working appears here."])).toBe("unknown");
    expect(detect([], "project")).toBe("unknown");
    expect(detect([composer])).toBe("unknown");
    expect(detect([composer, "gpt-5.4 can use tools."])).toBe("unknown");
    expect(detect([composer, "Other text", "85% context left"])).toBe("unknown");
    expect(detect([composer, "101% context left"])).toBe("unknown");
  });

  it("bounds screen inspection to the most recent rows and width", () => {
    expect(detect([active, ...Array(12).fill("")])).toBe("unknown");
    expect(detect([" ".repeat(512) + active])).toBe("unknown");
  });
});
