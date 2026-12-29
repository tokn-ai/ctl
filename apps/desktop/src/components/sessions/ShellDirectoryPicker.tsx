import { useId, useLayoutEffect, useMemo, useRef, useState } from "react";
import { useCommandScope } from "../../features/commands/CommandContext";
import { QUICK_INPUT_IDS } from "../../features/commands/commandIds";
import { useLocale } from "../../features/i18n/LocaleContext";
import { directoryDraftKey, matchingFolders, shellFolders, type ShellFolderSources } from "../../features/sessions/shellFolders";
import { targetLabel } from "../../features/targets/targets";
import type { ConnectionTarget, WindowsShell } from "../../lib/types";
import { QuickInputHeading } from "../commands/QuickInput";
import { QuickInputFrame } from "../commands/QuickInputFrame";
import { InlineFeedback } from "../feedback/InlineFeedback";
import { DirectoryLabel } from "../ui/DirectoryLabel";
import { Icon } from "../ui/Icon";
import { SearchLabel } from "../ui/SearchLabel";
import "./shellDirectoryPicker.css";

export interface DirectoryDraft {
  value: string;
  from_folder: boolean;
}

interface Props {
  target: ConnectionTarget;
  shell?: WindowsShell;
  onShellChange?(shell: WindowsShell): void;
  folders?: ShellFolderSources;
  draft?: DirectoryDraft;
  error: string | null;
  onChange(draft: DirectoryDraft): void;
  onSubmit(directory: string | null): void;
  onBack(): void;
  onCancel(): void;
}

/** Choosing a folder fills the editable path. Only a separate submission can start a shell. */
export function ShellDirectoryPicker({ target, shell, onShellChange, folders, draft, error, onChange, onSubmit, onBack, onCancel }: Props) {
  const { t, locale } = useLocale();
  const [{ value, from_folder }, setDraft] = useState<DirectoryDraft>(draft ?? { value: "", from_folder: false });
  const [list_mode, setListMode] = useState<"suggest" | "all" | "closed">(from_folder ? "closed" : "suggest");
  const [selected, setSelected] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const list_id = useId();
  const hint_id = useId();
  const options = useMemo(() => shellFolders(target, folders), [target, folders]);
  const current = folders?.current_folder;
  const current_cwd = current && directoryDraftKey(current.target) === directoryDraftKey(target) ? current.cwd : null;
  const current_label = t("new_shell.current_folder");
  // Typing filters suggestions. Browsing explicitly leaves the draft untouched.
  const query = list_mode === "suggest" ? value : "";
  const rows = matchingFolders(options, query, locale);
  const show_folders = options.length > 0 && list_mode !== "closed";
  const expanded = show_folders && rows.length > 0;
  const index = rows.findIndex(({ cwd }) => cwd === selected);
  const host = target.kind === "local" ? t("new_shell.local") : targetLabel(target, locale);
  const title = t("new_shell.on_host", { host });
  const label = target.kind === "local" ? t("new_shell.local_folders") : t("new_shell.folders", { host });

  useLayoutEffect(() => {
    if (!list.current) return;
    if (index < 0) list.current.scrollTop = 0;
    else list.current.children[index]?.scrollIntoView?.({ block: "nearest" });
  }, [index, value]);

  function edit(value: string, from_folder = false) {
    setSelected(null);
    setListMode(from_folder ? "closed" : "suggest");
    const next = { value, from_folder };
    setDraft(next);
    onChange(next);
  }

  function fill(cwd: string) {
    edit(cwd, true);
    input.current?.focus();
  }

  function browse(open: boolean) {
    setSelected(null);
    setListMode(open ? "all" : "closed");
    input.current?.focus();
  }

  function escape() {
    if (expanded && (selected !== null || list_mode === "all")) browse(false);
    else onCancel();
  }

  function accept() {
    if (selected !== null) {
      // A refresh might have removed the highlighted path. Never submit the filter in its place.
      if (index >= 0) fill(rows[index].cwd);
      else setSelected(null);
      return;
    }
    onSubmit(from_folder ? value : value.trim() || null);
  }

  const category = t("command.category_dialog");
  const dispatcher = useCommandScope({ commands: [
    { id: QUICK_INPUT_IDS.cancel, category, title: t("dialog.command_cancel"), enabled: true, run: escape },
    { id: QUICK_INPUT_IDS.back, category, title: t("dialog.command_back"), enabled: true, run: onBack },
    { id: QUICK_INPUT_IDS.accept, category, title: t("dialog.command_accept"), enabled: true, run: accept },
  ] });
  const clear = t("new_shell.clear_directory");
  const toggle = t(expanded ? "new_shell.hide_folders" : "new_shell.show_folders");
  return <QuickInputFrame className="shell-directory-picker" title={title} onDismiss={onCancel}>
    <QuickInputHeading title={title} onCancel={() => dispatcher.execute(QUICK_INPUT_IDS.cancel)}>
      <button type="button" onClick={() => dispatcher.execute(QUICK_INPUT_IDS.back)}>
        {t("new_shell.change_host")}
      </button>
    </QuickInputHeading>
    {shell && <label className="shell-profile">
      {t("new_shell.profile")}
      <select value={shell} onChange={(event) => onShellChange?.(event.currentTarget.value as WindowsShell)}>
        <option value="cmd">{t("new_shell.cmd")}</option>
        <option value="powershell">Windows PowerShell</option>
        <option value="pwsh">PowerShell (pwsh)</option>
        <option value="wsl">WSL</option>
        <option value="mingw">MinGW Bash</option>
      </select>
    </label>}
    <p id={hint_id} className="quick-input-description">
      {target.kind === "local_wsl" || shell === "wsl" ? t("new_shell.wsl_hint") : t("new_shell.directory_hint", {
        chosen: String(from_folder && options.length > 0), ssh: String(target.kind === "ssh"),
      })}
    </p>
    <form onSubmit={(event) => {
      event.preventDefault();
      dispatcher.execute(QUICK_INPUT_IDS.accept);
    }}>
      <div className="shell-directory-field">
        {options.length ? <button type="button" className="shell-folder-toggle icon-button"
          aria-label={toggle} title={toggle} aria-expanded={expanded}
          aria-controls={expanded ? list_id : undefined} onClick={() => browse(!expanded)}>
          <Icon name="folder" size={16} />
          <Icon name={expanded ? "chevron_up" : "chevron_down"} size={12} />
        </button> : <Icon name="folder" size={16} />}
        <div className="shell-directory-editor" data-path={value}>
          <textarea ref={input} rows={1} wrap="soft" aria-multiline="false"
            aria-label={t("new_shell.working_directory")} aria-describedby={hint_id}
            aria-autocomplete={options.length ? "list" : undefined}
            aria-haspopup={options.length ? "listbox" : undefined}
            aria-controls={expanded ? list_id : undefined}
            aria-activedescendant={index < 0 ? undefined : `${list_id}-${index}`}
            value={value} placeholder={t("new_shell.home_directory")} autoFocus autoComplete="off" spellCheck={false}
            onChange={(event) => edit(event.currentTarget.value.replace(/[\r\n]/g, ""))}
            onKeyDown={(event) => {
              if (event.nativeEvent.isComposing) return;
              const modified = event.altKey || event.ctrlKey || event.metaKey || event.shiftKey;
              if (event.key === "Enter") {
                event.preventDefault();
                if (!modified && !event.repeat) dispatcher.execute(QUICK_INPUT_IDS.accept);
                return;
              }
              if (modified || !options.length || (event.key !== "ArrowDown" && event.key !== "ArrowUp")) return;
              event.preventDefault();
              // With no visible matches, browse all folders just like the folder button.
              const choices = expanded ? rows : options;
              if (!expanded) setListMode("all");
              const move = event.key === "ArrowDown" ? 1 : -1;
              const start = index < 0 && move < 0 ? 0 : index;
              setSelected(choices[(start + move + choices.length) % choices.length].cwd);
            }} />
        </div>
        {value && <button type="button" className="icon-button" aria-label={clear} title={clear}
          onClick={() => { edit(""); input.current?.focus(); }}><Icon name="close" size={14} /></button>}
      </div>
      <button className="button-primary" type="submit">{t(index < 0 ? "new_shell.create" : "new_shell.use_folder")}</button>
    </form>
    {error && <InlineFeedback>{error}</InlineFeedback>}
    {show_folders && <>
      <div className="shell-folder-heading"><strong>{label}</strong>
        <span aria-live="polite">{t("workspace.session_count", { count: rows.length, total: options.length })}</span>
      </div>
      <div id={list_id} role="listbox" ref={list} aria-label={label} hidden={!rows.length}
        className="command-palette-results">
        {rows.map(({ cwd, path, name, count }, i) => (
          <button key={cwd} type="button" role="option" tabIndex={-1} aria-selected={index === i}
            aria-label={[path, cwd === current_cwd && current_label, count > 1 ? `${name} +${count - 1}` : name]
              .filter(Boolean).join(" · ")}
            title={`${cwd} · ${name}`} id={`${list_id}-${i}`}
            className={`command-palette-option${i === index ? " selected" : ""}`} onClick={() => fill(cwd)}>
            <Icon name="folder" size={15} />
            <DirectoryLabel directory={path} query={query} />
            {cwd === current_cwd && <span className="shell-folder-current">{current_label}</span>}
            <span className="shell-folder-session"><SearchLabel text={name} query={query} /></span>
            {count > 1 && <span className="shell-folder-count">+{count - 1}</span>}
          </button>
        ))}
      </div>
      {!rows.length && <p role="status" className="quick-input-description">{t("new_shell.no_folders")}</p>}
    </>}
  </QuickInputFrame>;
}
