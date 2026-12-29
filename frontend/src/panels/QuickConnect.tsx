import { useState } from "react";
import { quickConnect } from "../state/actions";
import { Icon } from "../ui/Icon";

/** user@host[:port] field with a Connect button. */
export function QuickConnect({ onDone, autoFocus }: { onDone?: () => void; autoFocus?: boolean }) {
  const [target, setTarget] = useState("");
  return (
    <form
      className="quick-connect"
      onSubmit={(e) => {
        e.preventDefault();
        const t = target;
        setTarget("");
        onDone?.();
        void quickConnect(t);
      }}
    >
      <label className="qc-field">
        <Icon name="bolt" size={14} />
        <input
          value={target}
          onChange={(e) => setTarget(e.target.value)}
          placeholder="user@host"
          aria-label="Quick connect, user at host"
          spellCheck={false}
          autoCapitalize="off"
          autoFocus={autoFocus}
          data-autofocus={autoFocus ? "" : undefined}
        />
      </label>
      <button type="submit" className="btn btn-primary" disabled={!target.trim()}>
        Connect
      </button>
    </form>
  );
}
