import { Icon } from "../ui/Icon";
import { localShellItems } from "../ui/commandMenu";
import { Menu } from "../ui/Menu";

/** Caret beside a "New local terminal" button: lists the detected shells by name (the button itself opens the default). */
export function LocalShellMenu({ className }: { className?: string }) {
  return <Menu className={`shell-caret ${className ?? ""}`} ariaLabel="Choose a local shell" buttonContent={<Icon name="chevDown" size={12} />} items={() => localShellItems()} />;
}
