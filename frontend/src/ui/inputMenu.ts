import type { MenuItem } from "./Menu";

const TEXT_TYPES = ["text", "search", "password", "number", "email", "url", "tel"];

/** Cut, copy, paste and select all for a text field; null if the target is not one. */
export function inputMenuItems(target: EventTarget | null): MenuItem[] | null {
  const isText = target instanceof HTMLTextAreaElement || (target instanceof HTMLInputElement && TEXT_TYPES.includes(target.type));
  if (!isText || target.disabled) return null;
  const el = target;
  const secret = el.type === "password";
  // Number inputs do not expose their selection, so assume there may be one.
  const selected = el.selectionStart === null || el.selectionStart !== el.selectionEnd;
  // execCommand keeps the browser's undo history and fires the input event React listens for.
  const run = (cmd: string, value?: string) => {
    el.focus();
    document.execCommand(cmd, false, value);
  };
  return [
    { label: "Cut", disabled: !selected || secret || el.readOnly, onSelect: () => run("cut") },
    { label: "Copy", disabled: !selected || secret, onSelect: () => run("copy") },
    {
      label: "Paste",
      disabled: el.readOnly,
      onSelect: () =>
        void navigator.clipboard
          ?.readText()
          .then((t) => run("insertText", el instanceof HTMLTextAreaElement ? t : t.replace(/[\r\n]+/g, " ")))
          .catch(() => undefined),
    },
    "separator",
    {
      label: "Select all",
      disabled: !el.value,
      onSelect: () => {
        el.focus();
        el.select();
      },
    },
  ];
}
