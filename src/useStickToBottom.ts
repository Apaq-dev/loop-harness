import { useCallback, useEffect, useRef, useState } from "react";

/**
 * Log-tail scrolling for a scroll container: keep it pinned to the bottom as new
 * content arrives, but ONLY while the user is already at the bottom — so reading
 * back through history isn't yanked down. Exposes `atBottom` so callers can show
 * a "jump to latest" affordance, and `jump()` to snap back down. (#2 polish)
 *
 * Pass the content dependencies (messages, stream text…) so it re-pins on change.
 */
export function useStickToBottom<T extends HTMLElement>(deps: unknown[]) {
  const ref = useRef<T>(null);
  const [atBottom, setAtBottom] = useState(true);

  const onScroll = useCallback(() => {
    const el = ref.current;
    if (el) setAtBottom(el.scrollHeight - el.scrollTop - el.clientHeight < 48);
  }, []);

  const jump = useCallback(() => {
    const el = ref.current;
    if (el) el.scrollTop = el.scrollHeight;
    setAtBottom(true);
  }, []);

  useEffect(() => {
    if (!atBottom) return;
    const el = ref.current;
    if (el) el.scrollTop = el.scrollHeight;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, deps);

  return { ref, atBottom, onScroll, jump };
}
