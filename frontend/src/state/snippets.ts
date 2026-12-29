import type { Snippet } from "../ipc/types";
import { openDialog, paneInput, requestPaste, focusTerminal, toast, updateSettings } from "./actions";
import { selectFocusedLeaf, useApp } from "./store";

// Saved commands. They go into the focused terminal like a paste, so several
// lines (or typing in all panes) ask first, and nothing runs until Enter is
// pressed unless the snippet says to run right away. `{{name}}` asks for a value.

const VAR = /\{\{\s*([\p{L}\p{N}_ .-]{1,40}?)\s*\}\}/gu;

/** The names in `{{…}}`, each once, in order. */
export function snippetVariables(command: string): string[] {
  return [...new Set(Array.from(command.matchAll(VAR), (m) => m[1]!))];
}

export function fillSnippet(command: string, values: Record<string, string>): string {
  return command.replace(VAR, (_, name: string) => values[name] ?? "");
}

/** Puts a snippet into the focused terminal, asking for its values first if it has any. */
export function insertSnippet(s: Snippet): void {
  if (snippetVariables(s.command).length > 0) openDialog({ kind: "snippetValues", snippetId: s.id });
  else sendSnippet(s, s.command);
}

export function sendSnippet(s: Snippet, text: string): void {
  const l = selectFocusedLeaf(useApp.getState());
  if (l?.status !== "live") {
    toast("Open a terminal first.", "error");
    return;
  }
  // A one-line snippet set to run is typed with Enter. Everything else goes through the paste check.
  if (s.run && !/[\r\n]/.test(text)) paneInput(l.id, `${text}\r`);
  else requestPaste(l.id, text);
  focusTerminal(l.id);
}

const newId = () => `s${Date.now().toString(36)}${Math.floor(Math.random() * 1296).toString(36)}`;

export async function saveSnippet(s: Snippet): Promise<void> {
  const list = useApp.getState().settings.snippets;
  const clean = { ...s, id: s.id || newId(), title: s.title.trim(), command: s.command.replace(/\r\n?/g, "\n").replace(/\n+$/, "") };
  await updateSettings({ snippets: list.some((x) => x.id === clean.id) ? list.map((x) => (x.id === clean.id ? clean : x)) : [...list, clean] });
}

export async function deleteSnippet(id: string): Promise<void> {
  await updateSettings({ snippets: useApp.getState().settings.snippets.filter((x) => x.id !== id) });
}

/** Catches the obvious mistake of saving a password: snippets are plain text on disk. */
export function looksSecret(command: string): boolean {
  return /(pass(word|wd|phrase)?|secret|token|api[_-]?key)\s*[=:]\s*(?!\{\{|\$)\S+|--(password|token|secret)[= ](?!\{\{|\$)\S+|PRIVATE KEY-----|sshpass\s+-p\s*(?!\{\{|\$)\S+/i.test(command);
}
