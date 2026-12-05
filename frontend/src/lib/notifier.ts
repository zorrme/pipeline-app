/** Tiny external store for transient notices (mutation errors, locked-mode hints) so
 * failure feedback never has to be threaded through prop drilling. */

export type NoticeLevel = 'info' | 'error';

export interface Notice {
  id: number;
  level: NoticeLevel;
  text: string;
}

const MAX_VISIBLE = 4;
const listeners = new Set<() => void>();
let notices: readonly Notice[] = [];
let nextId = 1;

export function notify(text: string, level: NoticeLevel = 'info'): void {
  const notice: Notice = { id: nextId++, level, text };
  notices = [notice, ...notices].slice(0, MAX_VISIBLE);
  listeners.forEach(listener => listener());
}

export function clearNotices(): void {
  notices = [];
  listeners.forEach(listener => listener());
}

export function subscribeNotice(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Stable module-level reference — `useSyncExternalStore` safe. */
export function getNoticeSnapshot(): readonly Notice[] {
  return notices;
}
