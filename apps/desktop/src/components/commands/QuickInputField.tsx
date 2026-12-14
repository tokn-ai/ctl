import { Fragment, useEffect, useId, useLayoutEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { useLocale } from "../../features/i18n/LocaleContext";

export interface QuickInputSuggestions {
  label: string;
  items: readonly { id: string; label: string; detail?: string; group?: string }[];
  loading?: boolean;
  loading_message?: string;
  empty_message?: string;
  no_match_message?: string;
  warning?: string;
}

export interface QuickInputFieldMode {
  kind: "input";
  label: string;
  initial_value?: string;
  select_initial?: boolean;
  placeholder?: string;
  secret?: boolean;
  submit_label?: string;
  submit_disabled?: boolean;
  described_by?: string;
  invalid?: boolean;
  suggestions?: QuickInputSuggestions;
  additional_field?: ReactNode;
}

interface QuickInputFieldProps {
  mode: QuickInputFieldMode;
  onSubmit(value: string): void;
  onChange?(value: string): void;
  submissionValue?: RefObject<() => string>;
}

/** Group contiguous options without changing their keyboard-selection indices. */
export function QuickInputOptionGroups<Item extends { id: string; group?: string }>({
  items,
  renderOption,
}: {
  items: readonly Item[];
  renderOption(item: Item, index: number): ReactNode;
}) {
  const groups: { label?: string; start_index: number; items: Item[] }[] = [];
  items.forEach((item, index) => {
    const label = item.group || undefined;
    const previous = groups[groups.length - 1];
    if (previous && previous.label === label) previous.items.push(item);
    else groups.push({ label, start_index: index, items: [item] });
  });
  return groups.map((group) => {
    const options = group.items.map((item, offset) => renderOption(item, group.start_index + offset));
    return group.label ? (
      <div key={group.items[0].id} className="quick-input-group" role="group" aria-label={group.label}>
        <div className="quick-input-group-heading">{group.label}</div>
        {options}
      </div>
    ) : <Fragment key={group.items[0].id}>{options}</Fragment>;
  });
}

/** Editable input with optional suggestions; selection never overwrites a draft. */
export function QuickInputField({
  mode,
  onSubmit,
  onChange,
  submissionValue,
}: QuickInputFieldProps) {
  const { t, locale } = useLocale();
  const [value, setValue] = useState(mode.initial_value ?? "");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const listId = useId();
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  useLayoutEffect(() => {
    if (mode.select_initial && !mode.secret) inputRef.current?.select();
  }, [mode.select_initial, mode.secret]);
  const suggestions = mode.secret ? undefined : mode.suggestions;
  const query = mode.secret ? "" : value.trim().toLocaleLowerCase(locale);
  const items =
    suggestions?.items.filter((item) =>
      [item.label, item.id, item.detail].some((text) => text?.toLocaleLowerCase(locale).includes(query)),
    ) ?? [];
  const selectedIndex = items.findIndex((item) => item.id === selectedId);
  const selected = items[selectedIndex];
  if (submissionValue)
    submissionValue.current = () =>
      mode.secret
        ? (inputRef.current?.value ?? "")
        : (selected?.id ?? value);
  useEffect(() => {
    // React clears refs before effect cleanup; retain the node to clear detached inputs too.
    const input = inputRef.current;
    return () => {
      if (mode.secret && input) input.value = "";
    };
  }, [mode.secret]);
  const status = suggestions?.loading
    ? (suggestions.loading_message ?? t("dialog.loading_suggestions"))
    : items.length === 0 && suggestions
      ? query
        ? (suggestions.no_match_message ??
          t("dialog.no_matching_suggestions"))
        : (suggestions.empty_message ?? t("dialog.no_suggestions"))
      : undefined;

  return (
    <>
      <form
        onSubmit={(event) => {
          event.preventDefault();
          if (mode.submit_disabled) return;
          const submitted = mode.secret
            ? (inputRef.current?.value ?? "")
            : (selected?.id ?? value);
          onSubmit(submitted);
          if (mode.secret && inputRef.current) inputRef.current.value = "";
        }}
      >
        <div className="command-palette-input-row">
          <span aria-hidden="true">›</span>
          <input
            ref={inputRef}
            aria-label={mode.label}
            aria-describedby={mode.described_by}
            aria-invalid={mode.invalid || undefined}
            type={mode.secret ? "password" : "text"}
            role={suggestions ? "combobox" : undefined}
            aria-autocomplete={suggestions ? "list" : undefined}
            aria-controls={suggestions ? listId : undefined}
            aria-expanded={suggestions ? true : undefined}
            aria-activedescendant={
              selected ? `${listId}-${selectedIndex}` : undefined
            }
            value={mode.secret ? undefined : value}
            defaultValue={mode.secret ? (mode.initial_value ?? "") : undefined}
            onChange={(event) => {
              if (mode.secret) return;
              setValue(event.currentTarget.value);
              setSelectedId(null);
              onChange?.(event.currentTarget.value);
            }}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              if (event.key === "Enter" && event.repeat) {
                event.preventDefault();
                return;
              }
              if (
                !items.length ||
                (event.key !== "ArrowDown" && event.key !== "ArrowUp")
              )
                return;
              event.preventDefault();
              const next =
                selectedIndex < 0
                  ? event.key === "ArrowDown"
                    ? 0
                    : items.length - 1
                  : (selectedIndex +
                      (event.key === "ArrowDown" ? 1 : -1) +
                      items.length) %
                    items.length;
              setSelectedId(items[next].id);
              listRef.current?.querySelectorAll<HTMLElement>('[role="option"]')[next]?.scrollIntoView?.({
                block: "nearest",
              });
            }}
            placeholder={mode.placeholder}
            autoFocus
            autoComplete="off"
            spellCheck={false}
          />
          <button type="submit" disabled={mode.submit_disabled}>{mode.submit_label ?? t("dialog.continue")}</button>
        </div>
        {mode.additional_field}
      </form>
      {suggestions ? (
        <>
          <div
            ref={listRef}
            id={listId}
            className="command-palette-results"
            role="listbox"
            aria-label={suggestions.label}
            aria-busy={suggestions.loading ?? false}
          >
            <QuickInputOptionGroups items={items} renderOption={(item, index) => (
              <button
                type="button"
                role="option"
                tabIndex={-1}
                id={`${listId}-${index}`}
                key={item.id}
                aria-selected={item.id === selected?.id}
                className={`command-palette-option ${item.id === selected?.id ? "selected" : ""}`}
                onClick={() => onSubmit(item.id)}
              >
                <span>
                  {item.label}
                  {item.detail ? <small className="quick-input-detail">{item.detail}</small> : null}
                </span>
              </button>
            )} />
          </div>
          {status ? (
            <p className="quick-input-description" role="status">
              {status}
            </p>
          ) : null}
          {suggestions.warning ? (
            <p className="quick-input-description" role="status">
              {suggestions.warning}
            </p>
          ) : null}
        </>
      ) : null}
    </>
  );
}
