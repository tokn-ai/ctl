// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TerminalSurface } from "./TerminalSurface";
import type { ComponentProps } from "react";
import type { FileLink, TerminalSize } from "../../lib/types";
import { LocaleProvider, useLocale } from "../../features/i18n/LocaleContext";
import { message } from "../../features/i18n/messages";
import { NotificationProvider } from "../../features/notifications/NotificationContext";
import { NotificationStore } from "../../features/notifications/NotificationStore";

const mocks = vi.hoisted(() => ({
  input: null as null | ((data: Uint8Array) => void),
  open_link: null as null | ((url: string) => void),
  copy_text: null as null | ((text: string) => void),
  copy_selection: vi.fn(() => true),
  select_all_output: vi.fn(),
  scroll: vi.fn(),
  open_file: null as null | ((file: FileLink) => void),
  preview: vi.fn(),
  open_external_url: vi.fn<(_: string) => Promise<void>>(),
  dispose: vi.fn(),
}));
vi.mock("../../lib/tauri", () => ({ openExternalUrl: mocks.open_external_url }));
vi.mock("../../features/files/FilePreview", () => ({ useFilePreview: () => ({ open: mocks.preview, focused: false }) }));
vi.mock("../../features/terminal/XtermRenderer", () => ({ XtermRenderer: class {
  constructor(_container: HTMLElement, input: (data: Uint8Array) => void, _size: TerminalSize, open_link: (url: string) => void, copy_text: (text: string) => void, open_file: (file: FileLink) => void) {
    mocks.input = input;
    mocks.open_link = open_link;
    mocks.copy_text = copy_text;
    mocks.open_file = open_file;
  }
  setLocale() {}
  setFontSize() {}
  copySelection = mocks.copy_selection;
  selectAllOutput = mocks.select_all_output;
  scrollOutput = mocks.scroll;
  dispose = mocks.dispose;
} }));
afterEach(() => { cleanup(); vi.clearAllMocks(); vi.unstubAllGlobals(); });

function renderSurface() {
  const store = new NotificationStore();
  const mounted = render(<NotificationProvider store={store}>
    <TerminalSurface phase="attached" hasSession has_cached_content onInput={vi.fn()} onReady={vi.fn()} />
  </NotificationProvider>);
  return { ...mounted, store };
}
describe("terminal language changes", () => {
  it("relabels a mounted terminal banner without restarting its renderer", () => {
    function TestTerminal() {
      const { setPreference } = useLocale();
      return <>
        <button type="button" onClick={() => setPreference("zh-Hans")}>Use Chinese</button>
        <TerminalSurface phase="disconnected" hasSession has_cached_content onInput={() => {}}
          onReady={() => {}} reconnect_error={message("attachment.connection_interrupted")} on_reconnect={() => {}} />
      </>;
    }

    try {
      render(<LocaleProvider><TestTerminal /></LocaleProvider>);
      expect(screen.getByRole("button", { name: "Reconnect" })).toBeTruthy();
      expect(screen.getByText("Connection interrupted.")).toBeTruthy();

      fireEvent.click(screen.getByRole("button", { name: "Use Chinese" }));

      expect(screen.getByRole("button", { name: "重新连接" })).toBeTruthy();
      expect(screen.getByText("连接已中断。")).toBeTruthy();
      expect(mocks.dispose).not.toHaveBeenCalled();
    } finally {
      localStorage.removeItem("ctmux.desktop.language");
      document.documentElement.removeAttribute("lang");
    }
  });
});

describe("terminal exit acknowledgement", () => {
  it("keeps the final rows clear and waits for a fresh Enter before dismissal", () => {
    const input = vi.fn(), dismiss = vi.fn(), ready = vi.fn(), parent = vi.fn();
    const props = { hasSession: true, has_cached_content: true, onInput: input, onReady: ready, on_dismiss: dismiss };
    const mounted = render(<div onKeyDown={parent}><TerminalSurface {...props} phase="attached" /></div>);
    mounted.rerender(<div onKeyDown={parent}><TerminalSurface {...props} phase="ended" ended_message="Exited (code 7)" /></div>);
    expect(mocks.dispose).not.toHaveBeenCalled();
    mocks.input?.(new Uint8Array([65]));
    expect(input).not.toHaveBeenCalled();
    const terminal = mounted.container.querySelector(".terminal-container")!;
    expect(screen.queryByText(/code 7/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    expect(fireEvent.keyDown(terminal, { key: "PageUp", shiftKey: true })).toBe(false);
    expect(mocks.scroll).toHaveBeenCalledWith("PageUp");
    expect(fireEvent.keyDown(terminal, { key: "Tab" })).toBe(true);
    fireEvent.keyDown(terminal, { key: "Enter", isComposing: true });
    parent.mockClear();
    fireEvent.keyDown(terminal, { key: "a" });
    fireEvent.keyDown(terminal, { key: "Enter", repeat: true });
    fireEvent.keyDown(terminal, { key: "Enter", shiftKey: true });
    expect(dismiss).not.toHaveBeenCalled();
    fireEvent.keyDown(terminal, { key: "Enter" });
    fireEvent.keyUp(terminal, { key: "Enter" });
    expect(dismiss).toHaveBeenCalledOnce();
    expect(parent).not.toHaveBeenCalled();
  });

  it("scrolls locally and keeps Tab and native shortcuts away from xterm after exit", () => {
    const dismiss = vi.fn();
    const mounted = render(<TerminalSurface phase="ended" ended_message="Exited" hasSession has_cached_content
      onInput={vi.fn()} onReady={vi.fn()} on_dismiss={dismiss} />);
    const terminal = mounted.container.querySelector(".terminal-container")!;
    const native = vi.fn();
    terminal.addEventListener("keydown", native);
    for (const key of ["PageUp", "ArrowUp", "Home", "PageDown", "ArrowDown", "End"]) {
      expect(fireEvent.keyDown(terminal, { key })).toBe(false);
      expect(mocks.scroll).toHaveBeenLastCalledWith(key);
    }
    expect(fireEvent.keyDown(terminal, { key: "Tab", shiftKey: true })).toBe(true);
    expect(fireEvent.keyDown(terminal, { key: "c", ctrlKey: true })).toBe(true);
    expect(native).not.toHaveBeenCalled();
    expect(dismiss).not.toHaveBeenCalled();
  });

  it.each(["keyup", "blur", "new press"])("stops repeats across pane removal until %s", (release) => {
    const props = { hasSession: true, has_cached_content: true, onInput: vi.fn(), onReady: vi.fn() };
    const exit = render(<TerminalSurface {...props} phase="ended" ended_message="Exited" on_dismiss={vi.fn()} />);
    fireEvent.keyDown(exit.container.querySelector(".terminal-container")!, { key: "Enter" });
    exit.unmount();
    const live = render(<TerminalSurface {...props} phase="attached" input_owned />);
    const next = live.container.querySelector(".terminal-container")!;
    const native = vi.fn();
    next.addEventListener("keydown", native);
    expect(fireEvent.keyDown(next, { key: "Enter", repeat: true })).toBe(false);
    expect(native).not.toHaveBeenCalled();
    expect(fireEvent.keyDown(next, { key: "x" })).toBe(true);
    if (release === "keyup") fireEvent.keyUp(next, { key: "Enter" });
    if (release === "blur") fireEvent(window, new Event("blur"));
    if (release === "new press") expect(fireEvent.keyDown(next, { key: "Enter" })).toBe(true);
    expect(fireEvent.keyDown(next, { key: "Enter", repeat: true })).toBe(true);
  });
  it("does not treat a reconnecting transport as an exited session", () => {
    const dismiss = vi.fn();
    const mounted = render(<TerminalSurface phase="reconnecting" hasSession has_cached_content onInput={vi.fn()} onReady={vi.fn()} on_dismiss={dismiss} />);
    fireEvent.keyDown(mounted.container.firstChild!, { key: "a" });
    expect(dismiss).not.toHaveBeenCalled();
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  });
});

describe("disconnected terminal recovery", () => {
  function offline(overrides: Partial<ComponentProps<typeof TerminalSurface>> = {}) {
    const reconnect = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const interaction = vi.fn<() => Promise<void>>().mockResolvedValue(undefined);
    const input = vi.fn();
    const parent = vi.fn();
    const props = {
      phase: "disconnected" as const, hasSession: true, has_cached_content: true,
      onInput: input, onReady: vi.fn(), on_reconnect: reconnect, on_reconnect_interaction: interaction,
      ...overrides,
    };
    const mounted = render(<div onKeyDown={parent}><TerminalSurface {...props} /></div>);
    const terminal_input = document.createElement("textarea");
    terminal_input.setAttribute("aria-label", "Terminal input");
    mounted.container.querySelector(".terminal-container")!.append(terminal_input);
    return { ...mounted, props, reconnect, interaction, input, parent, terminal_input };
  }

  it.each([
    ["disconnected", "Disconnected"], ["error", "Disconnected"], ["retry_wait", "Waiting to retry…"], ["reconnecting", "Reconnecting…"], ["connecting", "Connecting…"],
  ] as const)("shows %s beside cached output without a blocking overlay", (phase, label) => {
    const { container } = offline({ phase });
    expect(screen.getByRole("status").textContent).toContain(label);
    expect(container.querySelector(".terminal-overlay")).toBeNull();
    expect(container.querySelector(".terminal-disconnected")).not.toBeNull();
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it("shows the paused state and lets the user explicitly reconnect", async () => {
    const { reconnect, interaction } = offline({ phase: "error", retry_paused: true, reconnect_error: "Automatic retries stopped." });
    expect(screen.getByRole("status").textContent).toContain("Retries paused");
    const button = screen.getByRole("button", { name: "Reconnect" });
    expect(button.title).toBe("Automatic retries stopped.");
    await act(async () => { fireEvent.click(button); });
    expect(reconnect).toHaveBeenCalledOnce();
    expect(interaction).not.toHaveBeenCalled();
  });

  it("keeps session diagnostics and recovery in the same terminal while retaining its cached renderer", () => {
    const { container, props, reconnect, rerender } = offline({ reconnect_error: "The SSH transport closed." });
    const terminal = container.querySelector(".terminal-container");
    const banner = screen.getByRole("status", { name: "Session connection" });
    expect(banner.closest(".terminal-shell")?.contains(terminal)).toBe(true);
    expect(within(banner).getByText("The SSH transport closed.")).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Reconnect" })).toHaveLength(1);
    fireEvent.click(within(banner).getByRole("button", { name: "Reconnect" }));
    expect(reconnect).toHaveBeenCalledOnce();

    rerender(<div><TerminalSurface {...props} phase="retry_wait" reconnect_error="Retrying the existing session." /></div>);
    expect(screen.queryByText("The SSH transport closed.")).toBeNull();
    expect(within(screen.getByRole("status", { name: "Session connection" })).getByText("Retrying the existing session.")).toBeTruthy();
    expect(container.querySelector(".terminal-container")).toBe(terminal);
    expect(props.onReady).toHaveBeenCalledOnce();
    expect(mocks.dispose).not.toHaveBeenCalled();

    rerender(<div><TerminalSurface {...props} phase="attached" reconnect_error={null} /></div>);
    expect(screen.queryByRole("status", { name: "Session connection" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Reconnect" })).toBeNull();
    expect(container.querySelector(".terminal-container")).toBe(terminal);
    expect(props.onReady).toHaveBeenCalledOnce();
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it.each([
    { key: "a" }, { key: "A", shiftKey: true }, { key: "Enter" }, { key: "ArrowUp" }, { key: "Backspace" },
    { key: "PageDown" }, { key: "Home" },
  ])("consumes $key to request quiet recovery without forwarding the key", async (key) => {
    const { terminal_input, interaction, reconnect, parent, input } = offline();
    const terminal_key = vi.fn();
    terminal_input.addEventListener("keydown", terminal_key);
    let allowed = true;
    await act(async () => { allowed = fireEvent.keyDown(terminal_input, key); });
    expect(allowed).toBe(false);
    expect(interaction).toHaveBeenCalledOnce();
    expect(reconnect).not.toHaveBeenCalled();
    expect(mocks.scroll).not.toHaveBeenCalled();
    expect(terminal_key).not.toHaveBeenCalled();
    expect(parent).not.toHaveBeenCalled();
    mocks.input?.(new Uint8Array([65]));
    expect(input).not.toHaveBeenCalled();
  });

  it.each(["connecting", "reconnecting"] as const)("leaves no disabled retry target over the output while %s", (phase) => {
    const { terminal_input, interaction, reconnect, props, rerender } = offline();
    expect(fireEvent.keyDown(terminal_input, { key: "a", repeat: true })).toBe(false);
    expect(interaction).not.toHaveBeenCalled();
    rerender(<TerminalSurface {...props} phase={phase} />);
    const target = document.createElement("textarea");
    document.querySelector(".terminal-container")!.append(target);
    expect(fireEvent.keyDown(target, { key: "a" })).toBe(false);
    expect(screen.queryByRole("button", { name: "Reconnect" })).toBeNull();
    expect(screen.getByRole("status", { name: "Session connection" }).hasAttribute("data-compact")).toBe(true);
    expect(interaction).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
  });

  it("retains manual recovery in a short retry wait and expands for a specific diagnostic", () => {
    const { props, rerender, reconnect } = offline({ phase: "retry_wait", reconnect_error: message("attachment.connection_interrupted") });
    const notice = screen.getByRole("status", { name: "Session connection" });
    expect(notice.hasAttribute("data-compact")).toBe(true);
    expect(within(notice).getByText("Waiting to retry…")).toBeTruthy();
    fireEvent.click(within(notice).getByRole("button", { name: "Reconnect" }));
    expect(reconnect).toHaveBeenCalledOnce();
    rerender(<div><TerminalSurface {...props} reconnect_error="Could not reach the host." /></div>);
    expect(notice.hasAttribute("data-compact")).toBe(false);
    expect(within(notice).getByText("Could not reach the host.")).toBeTruthy();
    expect(within(notice).getByRole("button", { name: "Reconnect" })).toBeTruthy();
  });

  it.each([
    { key: "c", metaKey: true }, { key: "c", ctrlKey: true }, { key: "x", altKey: true },
    { key: "Shift", shiftKey: true }, { key: "Meta", metaKey: true }, { key: "PageUp", shiftKey: true },
    { key: "ArrowLeft", shiftKey: true }, { key: "あ", isComposing: true }, { key: "a", keyCode: 229 }, { key: "Dead" },
  ])("leaves local shortcuts, selection, and composition available: %j", (key) => {
    const { terminal_input, interaction, reconnect } = offline();
    expect(fireEvent.keyDown(terminal_input, key)).toBe(true);
    expect(interaction).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
  });

  it("leaves scroll, pointer selection, focus, and reconnect-button keyboard use local", () => {
    const { terminal_input, interaction, reconnect } = offline();
    fireEvent.wheel(terminal_input, { deltaY: -100 });
    fireEvent.mouseDown(terminal_input, { metaKey: true, buttons: 1 });
    fireEvent.mouseMove(terminal_input, { metaKey: true, buttons: 1, clientX: 40 });
    fireEvent.mouseUp(terminal_input, { metaKey: true });
    fireEvent.focus(terminal_input);
    expect(fireEvent.keyDown(screen.getByRole("button", { name: "Reconnect" }), { key: "Enter" })).toBe(true);
    expect(interaction).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
  });

  it("respects unavailable or temporarily disabled recovery", () => {
    const { terminal_input, props, rerender, interaction, reconnect } = offline({ reconnect_available: false });
    expect(screen.queryByRole("button", { name: "Reconnect" })).toBeNull();
    fireEvent.keyDown(terminal_input, { key: "a" });
    expect(interaction).not.toHaveBeenCalled();
    rerender(<TerminalSurface {...props} reconnect_available interaction_enabled={false} />);
    const target = document.createElement("textarea");
    document.querySelector(".terminal-container")!.append(target);
    expect(fireEvent.keyDown(target, { key: "a" })).toBe(true);
    expect((screen.getByRole("button", { name: "Reconnect" }) as HTMLButtonElement).disabled).toBe(true);
    expect(interaction).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
  });

  it("restores input and removes the connection signal without recreating the renderer", () => {
    const { props, input, rerender } = offline();
    rerender(<div><TerminalSurface {...props} phase="attached" /></div>);
    expect(screen.queryByRole("status")).toBeNull();
    expect(mocks.dispose).not.toHaveBeenCalled();
    mocks.input?.(new Uint8Array([65]));
    expect(input).toHaveBeenCalledExactlyOnceWith(new Uint8Array([65]));
  });

  it("leaves ended and empty terminals outside connection recovery", () => {
    const dismiss = vi.fn();
    const { props, terminal_input, interaction, reconnect, rerender } = offline({ phase: "ended", ended_message: "Terminal exited", on_dismiss: dismiss });
    expect(screen.queryByRole("button", { name: "Reconnect" })).toBeNull();
    fireEvent.keyDown(terminal_input, { key: "Enter" });
    expect(dismiss).toHaveBeenCalledOnce();
    rerender(<TerminalSurface {...props} phase="error" hasSession={false} ended_message={null} />);
    expect(screen.queryByRole("status")).toBeNull();
    expect(interaction).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
  });
});

describe("terminal keyboard navigation and copy shortcuts", () => {
  const copy = { key: "C", code: "KeyC", ctrlKey: true, shiftKey: true };
  function pane(platform: string, overrides: Partial<ComponentProps<typeof TerminalSurface>> = {}) {
    vi.stubGlobal("navigator", { platform });
    const dismiss = vi.fn(), reconnect = vi.fn(), onInput = vi.fn();
    const props = {
      phase: "attached" as const, hasSession: true, has_cached_content: true, input_owned: false,
      onReady: vi.fn(), onInput, on_reconnect_interaction: reconnect, on_dismiss: dismiss, ...overrides,
    };
    const mounted = render(<TerminalSurface {...props} />);
    const input = document.createElement("textarea");
    mounted.container.querySelector(".terminal-container")!.append(input);
    input.focus();
    const native = vi.fn();
    input.addEventListener("keydown", native);
    return { input, native, dismiss, reconnect, onInput, props, rerender: mounted.rerender };
  }

  it.each([
    { platform: "Linux", phase: "attached", input_owned: true },
    { platform: "Win32", phase: "attached", input_owned: false },
    { platform: "Linux", phase: "disconnected", input_owned: false },
    { platform: "MacIntel", phase: "attached", input_owned: false },
    { platform: "MacIntel", phase: "ended", input_owned: false },
    { platform: "Linux", phase: "ended", input_owned: false },
  ] as const)("selects only the focused output on $platform in $phase without copying", ({ platform, phase, input_owned }) => {
    const { input, native, onInput, dismiss, reconnect } = pane(platform, {
      phase, input_owned, ended_message: phase === "ended" ? "Process exited" : null,
    });
    const mac = platform === "MacIntel";
    const key = { key: "a", code: "KeyA", ctrlKey: !mac, shiftKey: !mac, metaKey: mac };
    expect(fireEvent.keyDown(input, key)).toBe(false);
    expect(fireEvent.keyDown(input, { ...key, repeat: true })).toBe(false);
    expect(mocks.select_all_output).toHaveBeenCalledOnce();
    expect(mocks.copy_selection).not.toHaveBeenCalled();
    expect(dismiss).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
    expect(onInput).not.toHaveBeenCalled();
    expect(native).not.toHaveBeenCalled();
  });

  it("respects Ctrl+A, composition and other modifiers, and ignores hidden or disabled terminals", () => {
    const { input, props, rerender, native } = pane("Linux", { input_owned: true });
    const key = { code: "KeyA", key: "A", ctrlKey: true, shiftKey: true };
    for (const change of [{ shiftKey: false }, { isComposing: true }, { keyCode: 229 }, { altKey: true }]) {
      expect(fireEvent.keyDown(input, { ...key, ...change })).toBe(true);
    }
    expect(native).toHaveBeenCalledTimes(4);
    input.parentElement!.hidden = true;
    expect(fireEvent.keyDown(input, key)).toBe(false);
    input.parentElement!.hidden = false;
    rerender(<TerminalSurface {...props} interaction_enabled={false} />);
    expect(fireEvent.keyDown(input, key)).toBe(false);
    expect(mocks.select_all_output).not.toHaveBeenCalled();
  });

  it("scrolls a read-only terminal locally until the user gains input", () => {
    const { input, native, dismiss, reconnect, onInput, props, rerender } = pane("MacIntel");
    const keys = ["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End"];
    for (const key of keys) expect(fireEvent.keyDown(input, { key })).toBe(false);
    expect(fireEvent.keyDown(input, { key: "ArrowUp", repeat: true })).toBe(false);
    expect(mocks.scroll.mock.calls).toEqual([...keys, "ArrowUp"].map(key => [key]));
    expect(native).not.toHaveBeenCalled();
    expect(onInput).not.toHaveBeenCalled();
    expect(dismiss).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();

    rerender(<TerminalSurface {...props} input_owned />);
    expect(document.activeElement).toBe(input);
    expect(mocks.dispose).not.toHaveBeenCalled();
    for (const key of keys) expect(fireEvent.keyDown(input, { key })).toBe(true);
    expect(native).toHaveBeenCalledTimes(keys.length);
    expect(mocks.scroll).toHaveBeenCalledTimes(keys.length + 1);
  });

  it("leaves modified keys, composition and unrelated keys alone in a read-only terminal", () => {
    const { input, native } = pane("Linux");
    const keys = [
      { key: "PageUp", shiftKey: true }, { key: "Home", ctrlKey: true },
      { key: "ArrowDown", metaKey: true }, { key: "ArrowUp", altKey: true },
      { key: "End", isComposing: true }, { key: "ArrowUp", keyCode: 229 },
      { key: "Enter" }, { key: "Tab" }, { key: "ArrowLeft" }, { key: "x" },
    ];
    for (const key of keys) expect(fireEvent.keyDown(input, key)).toBe(true);
    expect(native).toHaveBeenCalledTimes(keys.length);
    expect(mocks.scroll).not.toHaveBeenCalled();
  });

  it("keeps hidden or disabled read-only terminals still", () => {
    const { input, native, props, rerender } = pane("Linux");
    input.parentElement!.hidden = true;
    expect(fireEvent.keyDown(input, { key: "Home" })).toBe(false);
    input.parentElement!.hidden = false;
    rerender(<TerminalSurface {...props} interaction_enabled={false} />);
    expect(fireEvent.keyDown(input, { key: "End" })).toBe(false);
    expect(native).not.toHaveBeenCalled();
    expect(mocks.scroll).not.toHaveBeenCalled();
  });

  it.each(["Linux", "Win32"])("copies once in a read-only %s pane and leaves Ctrl+C to the shell", (platform) => {
    const { input, native } = pane(platform);
    expect(fireEvent.keyDown(input, copy)).toBe(false);
    fireEvent.keyDown(input, { ...copy, repeat: true });
    expect(native).not.toHaveBeenCalled();
    expect(mocks.copy_selection).toHaveBeenCalledOnce();
    for (const override of [{ shiftKey: false }, { altKey: true }, { isComposing: true }, { keyCode: 229 }]) {
      expect(fireEvent.keyDown(input, { ...copy, ...override })).toBe(true);
    }
    expect(native).toHaveBeenCalledTimes(4);
    expect(mocks.copy_selection).toHaveBeenCalledOnce();
  });

  it.each([
    { phase: "ended", ended_message: "Process exited" },
    { phase: "disconnected" },
  ] as const)("copies retained output without dismissal or reconnect in $phase", (props) => {
    const { input, dismiss, reconnect, onInput } = pane("Linux", props);
    expect(fireEvent.keyDown(input, copy)).toBe(false);
    expect(mocks.copy_selection).toHaveBeenCalledOnce();
    expect(dismiss).not.toHaveBeenCalled();
    expect(reconnect).not.toHaveBeenCalled();
    expect(onInput).not.toHaveBeenCalled();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(props.phase === "ended" ? dismiss : reconnect).toHaveBeenCalledOnce();
  });

  it("keeps the exited screen available to native macOS Copy", () => {
    const { input, native, dismiss } = pane("MacIntel", { phase: "ended", ended_message: "Process exited" });
    expect(fireEvent.keyDown(input, { key: "c", code: "KeyC", metaKey: true })).toBe(true);
    expect(native).toHaveBeenCalledOnce();
    expect(dismiss).not.toHaveBeenCalled();
    expect(mocks.copy_selection).not.toHaveBeenCalled();
  });

  it("ignores a shortcut sent to a hidden terminal", () => {
    const { input } = pane("Linux");
    input.parentElement!.hidden = true;
    expect(fireEvent.keyDown(input, copy)).toBe(false);
    expect(mocks.copy_selection).not.toHaveBeenCalled();
  });
});

describe("native terminal paste", () => {
  function pane(overrides: Partial<ComponentProps<typeof TerminalSurface>>) {
    const props = {
      phase: "attached" as const, hasSession: true, has_cached_content: true, input_owned: true,
      onReady: vi.fn(), onInput: vi.fn(), on_dismiss: vi.fn(),
      on_reconnect: vi.fn(), on_reconnect_interaction: vi.fn(), ...overrides,
    };
    const mounted = render(<TerminalSurface {...props} />);
    const input = document.createElement("textarea");
    mounted.container.querySelector(".terminal-container")!.append(input);
    input.focus();
    // xterm handles paste directly on the textarea, before React's bubble phase.
    const native = vi.fn((event: ClipboardEvent) => event.clipboardData?.getData("text/plain"));
    input.addEventListener("paste", native);
    const getData = vi.fn<(format: string) => string>(() => "  first\r\nsecond  ");
    const paste = () => fireEvent.paste(input, { clipboardData: { getData } });
    return { props, input, paste, native, getData, rerender: mounted.rerender };
  }

  it("blocks a read-only paste before xterm reads it and clears the hint on blur or gaining input", () => {
    const { props, input, paste, native, getData, rerender } = pane({ input_owned: false });
    expect(paste()).toBe(false);
    expect(native).not.toHaveBeenCalled();
    expect(getData).not.toHaveBeenCalled();
    expect(document.activeElement).toBe(input);
    expect(screen.getByRole("status").textContent).toContain("Paste blocked");
    act(() => input.blur());
    expect(screen.queryByRole("status")).toBeNull();

    input.focus();
    expect(paste()).toBe(false);
    expect(screen.getByRole("status").textContent).toContain("Paste blocked");
    rerender(<TerminalSurface {...props} input_owned />);
    expect(screen.queryByRole("status")).toBeNull();
    expect(native).not.toHaveBeenCalled();
    expect(props.onInput).not.toHaveBeenCalled();
    expect(paste()).toBe(true);
    expect(native).toHaveReturnedWith("  first\r\nsecond  ");
    expect(getData).toHaveBeenCalledExactlyOnceWith("text/plain");
  });

  it.each([
    { phase: "disconnected" },
    { phase: "attached", interaction_enabled: false },
    { phase: "ended", ended_message: "Terminal exited" },
  ] as const)("consumes paste without forwarding, reconnecting or dismissing in %j", (overrides) => {
    const { props, paste, native, getData } = pane(overrides);
    expect(paste()).toBe(false);
    expect(native).not.toHaveBeenCalled();
    expect(getData).not.toHaveBeenCalled();
    expect(props.onInput).not.toHaveBeenCalled();
    expect(props.on_reconnect).not.toHaveBeenCalled();
    expect(props.on_reconnect_interaction).not.toHaveBeenCalled();
    expect(props.on_dismiss).not.toHaveBeenCalled();
  });
});

describe("terminal browser links", () => {
  it("reports a failed local HTML launch without sending the path to the web URL opener", async () => {
    const store = new NotificationStore();
    const file_context = { target: { kind: "local" as const }, cwd: "/work" };
    render(<NotificationProvider store={store}>
      <TerminalSurface phase="attached" hasSession has_cached_content onInput={vi.fn()} onReady={vi.fn()} file_context={file_context} />
    </NotificationProvider>);
    const file = { path: "index.html", line: null, column: null };
    mocks.preview.mockRejectedValueOnce(new Error("Browser unavailable."));
    await act(async () => { mocks.open_file?.(file); });
    expect(mocks.preview).toHaveBeenCalledExactlyOnceWith({ ...file, ...file_context });
    expect(mocks.open_external_url).not.toHaveBeenCalled();
    expect(store.snapshot().entries).toEqual([expect.objectContaining({
      title: { id: "session.open_link_failed" }, message: "Browser unavailable.", severity: "error", toast_visible: true,
    })]);
  });

  it("keeps file resolution scoped to the original pane and its raw working directory", () => {
    const props = { phase: "attached" as const, hasSession: true, has_cached_content: true, onInput: vi.fn(), onReady: vi.fn() };
    render(<TerminalSurface {...props} file_context={{ target: { kind: "ssh", destination: "test-host" }, cwd: "/remote/project" }} />);
    const remote = mocks.open_file!;
    render(<TerminalSurface {...props} file_context={{ target: { kind: "local" }, cwd: "/local/project" }} />);
    const file = { path: "src/main.rs", line: 12, column: 4 };
    remote(file);
    mocks.open_file!(file);
    expect(mocks.preview.mock.calls.map(([request]) => request)).toEqual([
      { ...file, target: { kind: "ssh", destination: "test-host" }, cwd: "/remote/project" },
      { ...file, target: { kind: "local" }, cwd: "/local/project" },
    ]);
  });

  it("opens the detected URL and reports a failed launch through existing notifications", async () => {
    const { store } = renderSurface();
    const url = "https://example.com/docs?q=one&next=two#links";
    mocks.open_external_url.mockRejectedValueOnce({ code: "browser_open_failed", message: "Browser unavailable." });
    await act(async () => { mocks.open_link?.(url); });
    expect(mocks.open_external_url).toHaveBeenCalledExactlyOnceWith(url);
    expect(store.snapshot().entries).toEqual([expect.objectContaining({
      title: { id: "session.open_link_failed" }, message: "Browser unavailable.", severity: "error", toast_visible: true,
    })]);

    mocks.open_external_url.mockResolvedValueOnce();
    await act(async () => { mocks.open_link?.(url); });
    expect(store.snapshot().entries[0].toast_visible).toBe(false);
    expect(store.snapshot().entries[0].resolved_at).not.toBeNull();
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it("ignores a stale failure after a newer launch succeeds", async () => {
    const { store } = renderSurface();
    let reject_first!: (error: Error) => void;
    mocks.open_external_url.mockReturnValueOnce(new Promise<void>((_resolve, reject) => { reject_first = reject; }));
    mocks.open_external_url.mockResolvedValueOnce();
    await act(async () => {
      mocks.open_link?.("https://example.com/first");
      mocks.open_link?.("https://example.com/second");
    });
    await act(async () => { reject_first(new Error("First launch failed.")); });
    expect(store.snapshot().entries).toHaveLength(0);
  });

  it("does not report a late failure after the terminal is disposed", async () => {
    const { store, unmount } = renderSurface();
    let reject_open!: (error: Error) => void;
    mocks.open_external_url.mockReturnValueOnce(new Promise<void>((_resolve, reject) => { reject_open = reject; }));
    await act(async () => { mocks.open_link?.("https://example.com/"); });
    unmount();
    await act(async () => { reject_open(new Error("Launch failed.")); });
    expect(store.snapshot().entries).toHaveLength(0);
    expect(mocks.dispose).toHaveBeenCalledOnce();
  });
});

describe("terminal selection copying", () => {
  function clipboard() {
    const write_text = vi.fn<(_: string) => Promise<void>>().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText: write_text } });
    return write_text;
  }

  it("copies nonempty text immediately, preserves whitespace, and stays quiet on success", async () => {
    const write_text = clipboard();
    const { store } = renderSurface();
    const text = "  first line\nsecond line  ";
    await act(async () => {
      mocks.copy_text?.("");
      expect(write_text).not.toHaveBeenCalled();
      mocks.copy_text?.(text);
      expect(write_text).toHaveBeenCalledExactlyOnceWith(text);
    });
    expect(store.snapshot().entries).toHaveLength(0);
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it("reports clipboard failure independently of browser links and resolves it after a successful copy", async () => {
    const write_text = clipboard();
    const { store } = renderSurface();
    write_text.mockRejectedValueOnce(new Error("Clipboard permission denied."));
    await act(async () => { mocks.copy_text?.("selected text"); });
    expect(store.snapshot().entries).toEqual([expect.objectContaining({
      title: { id: "session.copy_failed" }, message: "Clipboard permission denied.", severity: "error", toast_visible: true,
    })]);

    mocks.open_external_url.mockResolvedValueOnce();
    await act(async () => { mocks.open_link?.("https://example.com/"); });
    expect(store.snapshot().entries[0].resolved_at).toBeNull();
    expect(store.snapshot().entries[0].toast_visible).toBe(true);

    await act(async () => { mocks.copy_text?.("selected text"); });
    expect(store.snapshot().entries[0].resolved_at).not.toBeNull();
    expect(store.snapshot().entries[0].toast_visible).toBe(false);
    expect(mocks.dispose).not.toHaveBeenCalled();
  });

  it("reports unavailable clipboard access without throwing from the gesture", async () => {
    vi.stubGlobal("navigator", {});
    const { store } = renderSurface();
    await act(async () => { mocks.copy_text?.("selected text"); });
    expect(store.snapshot().entries).toEqual([expect.objectContaining({
      title: { id: "session.copy_failed" }, message: { id: "session.clipboard_unavailable" },
    })]);
  });

  it("ignores a stale failure after a newer copy succeeds", async () => {
    const write_text = clipboard();
    const { store } = renderSurface();
    let reject_first!: (error: Error) => void;
    write_text.mockReturnValueOnce(new Promise<void>((_resolve, reject) => { reject_first = reject; }));
    await act(async () => {
      mocks.copy_text?.("first selection");
      mocks.copy_text?.("second selection");
    });
    await act(async () => { reject_first(new Error("First copy failed.")); });
    expect(store.snapshot().entries).toHaveLength(0);
  });

  it("does not let a stale success clear a newer copy failure", async () => {
    const write_text = clipboard();
    const { store } = renderSurface();
    let resolve_first!: () => void;
    write_text.mockReturnValueOnce(new Promise<void>((resolve) => { resolve_first = resolve; }));
    write_text.mockRejectedValueOnce(new Error("Second copy failed."));
    await act(async () => {
      mocks.copy_text?.("first selection");
      mocks.copy_text?.("second selection");
    });
    await act(async () => { resolve_first(); });
    expect(store.snapshot().entries).toEqual([expect.objectContaining({
      message: "Second copy failed.", resolved_at: null, toast_visible: true,
    })]);
  });

  it("ignores late results and callbacks after the terminal is disposed", async () => {
    const write_text = clipboard();
    const { store, unmount } = renderSurface();
    let reject_copy!: (error: Error) => void;
    write_text.mockReturnValueOnce(new Promise<void>((_resolve, reject) => { reject_copy = reject; }));
    await act(async () => { mocks.copy_text?.("selected text"); });
    unmount();
    await act(async () => {
      reject_copy(new Error("Copy failed."));
      mocks.copy_text?.("stale selection");
    });
    expect(write_text).toHaveBeenCalledExactlyOnceWith("selected text");
    expect(store.snapshot().entries).toHaveLength(0);
    expect(mocks.dispose).toHaveBeenCalledOnce();
  });
});
