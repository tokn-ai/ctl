// @vitest-environment jsdom
import { cleanup, render } from "@testing-library/react";
import { afterEach, expect, it } from "vitest";
import { TabHostLabel } from "../tabs/TabHostLabel";
import { DirectoryLabel } from "./DirectoryLabel";
import { SearchLabel } from "./SearchLabel";

afterEach(cleanup);

function expectHighlights(label: HTMLElement, text: string, ...matches: string[]) {
  expect(label.textContent).toBe(text);
  expect(Array.from(label.querySelectorAll("mark"), (mark) => mark.textContent)).toEqual(matches);
}

it("marks distinct terms in label order, preserving a contiguous phrase as one match", () => {
  const text = "Run Release tests on Builder";
  const { container, rerender } = render(<SearchLabel text={text} query="BUILDER release BUILD Release" />);
  expectHighlights(container, text, "Release", "Builder");
  rerender(<SearchLabel text={text} query="release TESTS" />);
  expectHighlights(container, text, "Release tests");
  rerender(<SearchLabel text={text} query="" />);
  expectHighlights(container, text);
});

it("keeps decomposed accents, ligatures and joined emoji intact across multiple marks", () => {
  const text = "Cafe\u0301 · oﬃce · 👩‍💻";
  const { container } = render(<SearchLabel text={text} query="💻 CAFÉ ff" />);
  expectHighlights(container, text, "Cafe\u0301", "ﬃ", "👩‍💻");
});

it("preserves folder separators when one term spans folders and another matches the leaf", () => {
  const directory = "~/Sources/Client/tests/Snapshots";
  const { getByTitle } = render(<DirectoryLabel directory={directory} query="SNAP staging sources/cli" />);
  expectHighlights(getByTitle(directory), directory, "Sources/Cli", "Snap");
});

it("highlights both sides of a split host label and keeps a match crossing the split whole", () => {
  const host = "Build-West region";
  const label = (query: string) => <TabHostLabel host={host} offset={5} query={query} />;
  const { container, rerender } = render(label("REGION buIld saved"));
  expectHighlights(container, host, "Build", "region");
  rerender(label("REGION ld-We"));
  expectHighlights(container, host, "ld-We", "region");
});
