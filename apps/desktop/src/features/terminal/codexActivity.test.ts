import { describe, expect, it } from "vitest";
import { codexActivity, codexProgramStatus } from "./codexActivity";

describe("Codex OSC 7501", () => {
  it.each(["idle", "working", "done", "error"])("recognizes the root %s state", (state) => {
    expect(codexProgramStatus(`state=${state}:app=codex`)).toBe(state);
  });

  it.each(["question", "auth", "permission"])("recognizes a %s blocking the active turn", (kind) => {
    expect(codexProgramStatus(`state=blocked:app=codex:kind=${kind}`)).toBe("blocked");
  });

  it("accepts reordered fields and a root clear", () => {
    expect(codexProgramStatus("app=codex:other=value:state=working")).toBe("working");
    expect(codexProgramStatus("state=clear")).toBe("clear");
  });

  it.each([
    "state=blocked:app=codex:kind=permission:id=startup/trust", "state=clear:id=startup/trust",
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
  ])("keeps the turn busy while a composer and questions are visible (%#)", (status) => {
    expect(detect([status, "", "Queued follow-up inputs", "1 question", "shift+tab to answer", composer])).toBe("working");
  });

  it("recognizes a spinner before a full status row has been painted", () => {
    expect(detect([composer, "? for shortcuts"], "⠏ project")).toBe("working");
    expect(detect([], "● ⠹ project")).toBe("working");
    expect(detect([], "Working")).toBe("working");
  });

  it("recognizes both blinking action titles even with a stale busy row", () => {
    expect(detect([active], "[ ! ] Action Required | project")).toBe("blocked");
    expect(detect([active], "[ . ] Action Required | project")).toBe("blocked");
  });

  it.each([
    "enter to submit answer · esc to interrupt", "Enter to submit all", "Enter to confirm or esc to cancel",
    "shift+tab to answer",
  ])("distinguishes requests for input from a finished turn (%#)", (prompt) => {
    expect(detect([prompt, composer, "85% context left"], null, true)).toBe("blocked");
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
