import { useEffect, useRef } from "react";
import { clockHms } from "../demoMode";
import { useApp } from "../state/store";

/** Connection and app event log (no secrets are ever logged). */
export function LogView() {
  const log = useApp((s) => s.log);
  const end = useRef<HTMLDivElement>(null);
  useEffect(() => {
    end.current?.scrollIntoView({ block: "end" });
  }, [log.length]);
  return (
    <div className="log-view" role="log" aria-live="polite">
      {log.map((l, i) => (
        <div key={i} className={`log-line ${l.level}`}>
          <span className="log-ts">{clockHms(l.ts)}</span> {l.text}
        </div>
      ))}
      <div ref={end} />
    </div>
  );
}
