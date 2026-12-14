// @vitest-environment jsdom
import { useState } from "react";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { TerminalFindBar } from "./TerminalFindBar";

afterEach(cleanup);

function findProps() {
  return {
    query: { term: "cache miss", case_sensitive: false, whole_word: false },
    result: { total: 4, current: 2, searching: false },
    on_query_change: vi.fn(),
    on_previous: vi.fn(),
    on_next: vi.fn(),
    on_jump: vi.fn(),
    on_seek: vi.fn(),
    on_close: vi.fn(),
  };
}

describe("TerminalFindBar", () => {
  it("lets a paste replace the initial selection and preserves surrounding spaces", async () => {
    const props = findProps();
    const user = userEvent.setup();
    render(<TerminalFindBar {...props} />);
    await user.paste(" task-42 ");
    expect(props.on_query_change).toHaveBeenCalledExactlyOnceWith({ term: " task-42 ", case_sensitive: false, whole_word: false });
  });

  it("focuses a local search input and sends the exact typed term to its owner", async () => {
    const props = findProps();
    function ControlledFindBar() {
      const [query, setQuery] = useState({ term: "", case_sensitive: false, whole_word: false });
      return <TerminalFindBar {...props} query={query} result={{ total: 0, current: 0, searching: true }} on_query_change={(value) => {
        props.on_query_change(value);
        setQuery(value);
      }} />;
    }
    render(<ControlledFindBar />);
    const bar = within(screen.getByRole("search", { name: "Find in terminal" }));
    const input = bar.getByRole<HTMLInputElement>("searchbox", { name: "Find in terminal" });
    expect(document.activeElement).toBe(input);
    expect(input.hasAttribute("data-local-shortcuts")).toBe(true);
    expect(bar.getByRole("status").textContent).toBe("");

    await userEvent.setup().type(input, " cache miss");
    expect(input.value).toBe(" cache miss");
    expect(props.on_query_change).toHaveBeenLastCalledWith({ term: " cache miss", case_sensitive: false, whole_word: false });
    expect(bar.getByRole("status").textContent).toBe("Searching…");
  });

  it("keeps the exact query and returns focus to the field after clicking Match case", async () => {
    const props = findProps();
    const mounted = render(<TerminalFindBar {...props} />);
    const input = screen.getByRole("searchbox");
    const toggle = screen.getByRole("button", { name: "Match case", pressed: false });
    const user = userEvent.setup();
    await user.click(toggle);
    const query = { ...props.query, case_sensitive: true };
    expect(props.on_query_change).toHaveBeenLastCalledWith(query);
    expect(document.activeElement).toBe(input);

    mounted.rerender(<TerminalFindBar {...props} query={query} result={{ total: 0, current: 0, searching: false }} />);
    expect(screen.getByRole("button", { name: "Match case", pressed: true })).toBe(toggle);
    await user.click(toggle);
    expect(props.on_query_change).toHaveBeenLastCalledWith(props.query);
  });

  it("reports search progress, empty results and the match position in one live region", () => {
    const props = findProps();
    const mounted = render(<TerminalFindBar {...props} result={{ total: 0, current: 0, searching: true }} />);
    const status = screen.getByRole("status");
    const previous = screen.getByRole<HTMLButtonElement>("button", { name: "Previous match" });
    const next = screen.getByRole<HTMLButtonElement>("button", { name: "Next match" });
    expect(status.textContent).toBe("Searching…");
    expect(previous.disabled).toBe(true);
    expect(next.disabled).toBe(true);

    mounted.rerender(<TerminalFindBar {...props} result={{ total: 0, current: 0, searching: false }} />);
    expect(status.textContent).toBe("No matches");
    expect(previous.disabled).toBe(true);
    expect(next.disabled).toBe(true);

    mounted.rerender(<TerminalFindBar {...props} />);
    expect(status.textContent).toBe("2 of 4");
    const counter = screen.getByTitle("2 of 4");
    expect(within(counter).getByText("2/4").getAttribute("aria-hidden")).toBe("true");
    expect(within(counter).getByRole("status")).toBe(status);
    expect(previous.disabled).toBe(false);
    expect(next.disabled).toBe(false);

    mounted.rerender(<TerminalFindBar {...props} result={{ total: 4, current: 0, searching: false }} />);
    expect(status.textContent).toBe("4 matches");
    expect(screen.queryByText("2/4")).toBeNull();
    expect(screen.queryByText("0/4")).toBeNull();
  });

  it("navigates the match map by keyboard and refocuses the query after a pointer jump", async () => {
    const props = findProps();
    const result = { ...props.result, map: { marks: [0, 0.2, 0.7, 0.9], active: 0.2 } };
    const user = userEvent.setup();
    const mounted = render(<TerminalFindBar {...props} result={result} />);
    const map = screen.getByRole("slider", {
      name: "Find matches in scrollback", value: { min: 1, max: 4, now: 2, text: "2 of 4" },
    });
    map.focus();
    await user.keyboard("{Home}{End}{ArrowLeft}{ArrowRight}");
    expect(props.on_seek.mock.calls).toEqual([[0], [1]]);
    expect(props.on_previous).toHaveBeenCalledOnce();
    expect(props.on_next).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(map);
    map.getBoundingClientRect = () => new DOMRect(40, 100, 200, 18);
    fireEvent.click(map, { clientX: 90 });
    expect(props.on_seek).toHaveBeenLastCalledWith(0.25);
    expect(document.activeElement).toBe(screen.getByRole("searchbox"));
    map.focus();
    mounted.rerender(<TerminalFindBar {...props} />);
    expect(screen.queryByRole("slider")).toBeNull();
    expect(document.activeElement).toBe(screen.getByRole("searchbox"));
  });

  it("navigates and closes with local keys while preserving search input focus", async () => {
    const props = findProps();
    const parent_keydown = vi.fn();
    render(<div onKeyDown={parent_keydown}><TerminalFindBar {...props} /></div>);
    const input = screen.getByRole("searchbox");
    const user = userEvent.setup();
    await user.keyboard("{Enter}{Shift>}{Enter}{/Shift}");
    expect(props.on_next).toHaveBeenCalledOnce();
    expect(props.on_previous).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(input);
    expect(parent_keydown.mock.calls.map(([event]) => event.key)).toEqual(["Shift"]);

    fireEvent.keyDown(input, { key: "Enter", isComposing: true });
    fireEvent.keyDown(input, { key: "Escape", keyCode: 229 });
    expect(props.on_next).toHaveBeenCalledOnce();
    expect(props.on_close).not.toHaveBeenCalled();

    await user.keyboard("{Escape}");
    expect(props.on_close).toHaveBeenCalledOnce();
  });

  it("edits the match number without treating Enter or Escape as query actions", async () => {
    const props = findProps();
    const user = userEvent.setup();
    render(<TerminalFindBar {...props} />);
    const query = screen.getByRole("searchbox");
    const edit = () => user.click(screen.getByRole("button", { name: "Go to match" }));
    await edit();
    const number = screen.getByRole<HTMLInputElement>("textbox", { name: "Match number" });
    expect(document.activeElement).toBe(number);
    expect(number.value).toBe("2");
    for (const invalid of ["0", "-1", "5", "1.5", "1e0"]) {
      fireEvent.change(number, { target: { value: invalid } });
      await user.keyboard("{Enter}");
      expect(number.getAttribute("aria-invalid")).toBe("true");
      expect(document.activeElement).toBe(number);
    }
    expect(props.on_jump).not.toHaveBeenCalled();
    fireEvent.change(number, { target: { value: "4" } });
    fireEvent.keyDown(number, { key: "Enter", isComposing: true });
    expect(props.on_jump).not.toHaveBeenCalled();
    await user.keyboard("{Enter}");
    expect(props.on_jump).toHaveBeenCalledExactlyOnceWith(4);
    expect(document.activeElement).toBe(query);
    await edit();
    await user.keyboard("1{Escape}");
    expect(document.activeElement).toBe(query);
    expect(props.on_jump).toHaveBeenCalledOnce();
    expect(props.on_close).not.toHaveBeenCalled();
    expect(props.on_next).not.toHaveBeenCalled();
  });

  it("allows independent native keyboard activation of each control", async () => {
    const props = findProps();
    render(<TerminalFindBar {...props} />);
    const user = userEvent.setup();
    for (const name of ["Match case", "Match whole word", "Go to match", "Previous match", "Next match", "Close find"]) {
      const button = screen.getByRole("button", { name });
      await user.tab();
      expect(document.activeElement).toBe(button);
      if (name !== "Go to match") await user.keyboard("{Enter}");
    }
    expect(props.on_query_change).toHaveBeenCalledWith({ ...props.query, case_sensitive: true });
    expect(props.on_query_change).toHaveBeenCalledWith({ ...props.query, whole_word: true });
    expect(props.on_previous).toHaveBeenCalledOnce();
    expect(props.on_next).toHaveBeenCalledOnce();
    expect(props.on_close).toHaveBeenCalledOnce();
  });
});
