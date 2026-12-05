import { useSyncExternalStore } from 'react';

import { clearNotices, getNoticeSnapshot, subscribeNotice } from '../lib/notifier';

/** Transient write-failure feedback (mutation errors, locked-mode hints). */
export function Notices() {
  const notices = useSyncExternalStore(subscribeNotice, getNoticeSnapshot);

  if (notices.length === 0) return null;

  return (
    <div className="notice-stack" role="status" aria-live="polite">
      {notices.map(notice => (
        <div key={notice.id} className={`notice ${notice.level}`}>
          <span>{notice.text}</span>
          <button
            type="button"
            className="notice-dismiss"
            aria-label="Dismiss notice"
            onClick={() => {
              clearNotices();
            }}
          >
            ✕
          </button>
        </div>
      ))}
    </div>
  );
}
